// Library: unified review side rail (group, events, intervals) and generic metadata panel.
var activeGameEventIndex = -1;
var selectedGameEventIndex = -1;
var selectedGameEventTime = null;
var gameEventRailCollapsed = false;
var gameEventRows = [];
var activeGamePlayIndex = -1;
var selectedGamePlayIndex = -1;
var selectedGamePlayPending = false;
var selectedGamePlayStart = null;
var selectedGamePlayEnd = null;
var gamePlayRows = [];

function eventRailPolicy(clip) {
  if (activeGroupName) return { enabled: true, group: true, title: "group clips" };
  if (!clip || !gameReviewEnabledForClip(clip)) return { enabled: false };
  const presentation = pluginPresentationForClip(clip);
  if (presentation && presentation.event_rail) return presentation.event_rail;
  if (clip.plugin_data_v1 && Array.isArray(clip.plugin_data_v1.markers) && clip.plugin_data_v1.markers.length) {
    return { enabled: true, plugin: true, title: "Match events" };
  }
  return null;
}

function playRailPolicy(clip) {
  if (activeGroupName) return { enabled: false };
  if (!clip || !gameReviewEnabledForClip(clip)) return { enabled: false };
  const presentation = pluginPresentationForClip(clip);
  if (presentation && presentation.play_rail) return presentation.play_rail;
  // Keep .review-body's 2-column grid single-rail: when Match events is active,
  // do not also open intervals in the side rail.
  const eventRail = eventRailPolicy(clip);
  if (eventRail && eventRail.enabled && clipMatchEventMarkers(clip).length) {
    return { enabled: false };
  }
  if (clip.plugin_data_v1 && Array.isArray(clip.plugin_data_v1.intervals) && clip.plugin_data_v1.intervals.length) {
    return { enabled: true, plugin: true, title: "Intervals" };
  }
  return null;
}

function metadataPanelPolicy(clip) {
  if (activeGroupName) return { enabled: false };
  if (!clip || !gameReviewEnabledForClip(clip)) return { enabled: false };
  const presentation = pluginPresentationForClip(clip);
  if (presentation && presentation.metadata_panel) return presentation.metadata_panel;
  if (
    clip.plugin_data_v1
    && (clip.plugin_data_v1.partial
      || (Array.isArray(clip.plugin_data_v1.metadata_groups) && clip.plugin_data_v1.metadata_groups.length))
  ) {
    return { enabled: true, plugin: true };
  }
  return null;
}

function syncReviewSideRailLayout() {
  const rail = $("review-side-rail");
  const reviewBody = rail ? rail.closest(".review-body") : null;
  if (!reviewBody) return;
  const visible = Boolean(rail && !rail.hidden);
  const collapsible = Boolean(visible && rail.dataset.railMode !== "intervals");
  reviewBody.classList.toggle("has-event-rail", visible);
  reviewBody.classList.toggle(
    "event-rail-collapsed",
    Boolean(collapsible && gameEventRailCollapsed),
  );
}

function clearGameEventSelection() {
  selectedGameEventIndex = -1;
  selectedGameEventTime = null;
}

function selectGameEvent(index, markerTime) {
  selectedGameEventIndex = index;
  selectedGameEventTime = Number.isFinite(markerTime) ? markerTime : null;
}

function selectedGameEventIndexForTime(currentTime) {
  if (selectedGameEventIndex < 0 || selectedGameEventTime == null) return -1;
  if (currentTime >= selectedGameEventTime - 0.15) {
    clearGameEventSelection();
    return -1;
  }
  return selectedGameEventIndex;
}

function clearGamePlaySelection() {
  selectedGamePlayIndex = -1;
  selectedGamePlayPending = false;
  selectedGamePlayStart = null;
  selectedGamePlayEnd = null;
}

function selectGamePlay(index, playStart, playEnd) {
  selectedGamePlayIndex = index;
  selectedGamePlayPending = true;
  selectedGamePlayStart = Number.isFinite(playStart) ? playStart : null;
  selectedGamePlayEnd = Number.isFinite(playEnd) ? playEnd : selectedGamePlayStart;
}

function selectedGamePlayIndexForTime(currentTime, options = {}) {
  if (selectedGamePlayIndex < 0 || selectedGamePlayStart == null) return -1;
  const t = Number(currentTime);
  const start = Number(selectedGamePlayStart);
  const end = Number.isFinite(selectedGamePlayEnd) ? Number(selectedGamePlayEnd) : start;
  const inSelectedPlay = Number.isFinite(t)
    && Number.isFinite(start)
    && t >= start - 0.15
    && t <= Math.max(start, end) + 0.15;
  if (options.keepGamePlaySelection || selectedGamePlayPending) {
    if (!options.keepGamePlaySelection) {
      if (inSelectedPlay) selectedGamePlayPending = false;
    }
    return selectedGamePlayIndex;
  }
  if (inSelectedPlay) return selectedGamePlayIndex;
  clearGamePlaySelection();
  return -1;
}

function syncGroupClipRail() {
  const activePath = currentClip && currentClip.path;
  const next = gameEventRows.findIndex((row) => activePath
    && PlayerCore.sameClipPath(row.dataset.groupClipPath, activePath));
  if (next === activeGameEventIndex) return;
  activeGameEventIndex = next;
  gameEventRows.forEach((row, index) => {
    const active = index === next;
    row.classList.toggle("active", Boolean(active));
    row.setAttribute("aria-current", active ? "true" : "false");
    if (active) row.scrollIntoView({ block: "nearest", inline: "nearest" });
  });
}

function clearGroupDragIndicators() {
  document.querySelectorAll(".group-clip-row.drag-before, .group-clip-row.drag-after")
    .forEach((row) => row.classList.remove("drag-before", "drag-after"));
}

var groupRailPosterQueue = new WeakMap();
var groupRailPosterWork = [];
var groupRailPosterActive = 0;
var groupRailPosterGeneration = 0;

function pumpGroupRailPosters() {
  while (groupRailPosterActive < POSTER_WORK_LIMIT && groupRailPosterWork.length) {
    const { path, thumb, generation } = groupRailPosterWork.shift();
    if (generation !== groupRailPosterGeneration || !thumb.isConnected) continue;
    groupRailPosterActive += 1;
    loadCardPoster(path, thumb).finally(() => {
      groupRailPosterActive -= 1;
      pumpGroupRailPosters();
    });
  }
}

function enqueueGroupRailPoster(thumb) {
  const request = groupRailPosterQueue.get(thumb);
  if (!request) return;
  groupRailPosterQueue.delete(thumb);
  groupRailPosterWork.push(request);
  pumpGroupRailPosters();
}

var groupRailPosterObserver =
  typeof IntersectionObserver === "function"
    ? new IntersectionObserver((entries, observer) => {
        for (const { target, isIntersecting } of entries) {
          if (!isIntersecting) continue;
          observer.unobserve(target);
          enqueueGroupRailPoster(target);
        }
      }, { rootMargin: "400px 0px" })
    : null;

function observeGroupRailPoster(path, thumb) {
  groupRailPosterQueue.set(thumb, { path, thumb, generation: groupRailPosterGeneration });
  if (groupRailPosterObserver) groupRailPosterObserver.observe(thumb);
  else Promise.resolve().then(() => enqueueGroupRailPoster(thumb));
}

function resetGroupRailPosters() {
  groupRailPosterObserver?.disconnect();
  groupRailPosterGeneration += 1;
  groupRailPosterQueue = new WeakMap();
  groupRailPosterWork = [];
}

function renderGroupClipRail() {
  resetGroupRailPosters();
  const group = activeGroup();
  if (!group) return;
  activeGameEventIndex = -1;
  const rail = $("review-side-rail");
  const toggle = $("review-side-rail-toggle");
  const list = $("review-side-rail-list");
  rail.dataset.railMode = "group";
  rail.classList.add("group-clip-rail");
  rail.classList.remove("game-play-rail");
  if (toggle) toggle.hidden = false;
  $("review-side-rail-title").textContent = group.name;
  $("review-side-rail-summary").textContent = `${group.members.length} clip${group.members.length === 1 ? "" : "s"} · drag to reorder`;
  list.replaceChildren();
  gameEventRows = [];
  gamePlayRows = [];
  group.members.forEach((clip, index) => {
    const item = document.createElement("li");
    item.className = "group-clip-row";
    item.draggable = true;
    item.dataset.groupClipPath = clip.path;

    const open = document.createElement("button");
    open.type = "button";
    open.className = "group-clip-open";
    open.dataset.groupClipPath = clip.path;
    const poster = document.createElement("span");
    poster.className = "group-clip-poster";
    poster.style.cssText = thumbGradient(clip);
    observeGroupRailPoster(clip.path, poster);
    const body = document.createElement("span");
    body.className = "group-clip-body";
    const title = document.createElement("strong");
    title.textContent = clipDisplayTitle(clip) || clip.name;
    const duration = Number(clip.duration_s ?? clip.markers?.duration_s);
    const meta = document.createElement("span");
    meta.textContent = [
      `${index + 1}`.padStart(2, "0"),
      Number.isFinite(duration) ? fmtDur(duration) : "",
      fmtMegabytes(clip.size_mb),
    ].filter(Boolean).join(" · ");
    body.append(title, meta);
    open.append(poster, body);
    open.title = "Click to play · Alt+Up/Down to reorder";
    open.addEventListener("click", () => openGroupMember(clip));
    open.addEventListener("keydown", (event) => {
      if (!event.altKey || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
      event.stopPropagation();
      const direction = event.key === "ArrowUp" ? "up" : "down";
      if ((direction === "up" && index === 0)
          || (direction === "down" && index === group.members.length - 1)) return;
      event.preventDefault();
      moveGroupClip(clip, direction);
    });
    gameEventRows.push(open);
    item.appendChild(open);
    item.addEventListener("dragstart", (event) => {
      groupDragSourcePath = clip.path;
      item.classList.add("dragging");
      if (event.dataTransfer) {
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData("text/plain", "clipline-group-member");
      }
    });
    item.addEventListener("dragover", (event) => {
      if (!groupDragSourcePath) return;
      event.preventDefault();
      clearGroupDragIndicators();
      const sourceIndex = group.members.findIndex((member) =>
        PlayerCore.sameClipPath(member.path, groupDragSourcePath));
      if (sourceIndex === index) return;
      item.classList.add(index < sourceIndex ? "drag-before" : "drag-after");
      if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    });
    item.addEventListener("drop", (event) => {
      event.preventDefault();
      const sourcePath = groupDragSourcePath;
      clearGroupDragIndicators();
      groupDragSourcePath = "";
      dropGroupClip(sourcePath, clip.path);
    });
    item.addEventListener("dragend", () => {
      groupDragSourcePath = "";
      item.classList.remove("dragging");
      clearGroupDragIndicators();
    });
    item.addEventListener("contextmenu", (event) => showGroupClipContextMenu(event, clip));
    list.appendChild(item);
  });
  rail.hidden = false;
  syncReviewSideRailLayout();
  setGameEventRailCollapsed(gameEventRailCollapsed);
  syncGroupClipRail();
}

function renderReviewSideRail(clip = currentClip) {
  const rail = $("review-side-rail");
  const toggle = $("review-side-rail-toggle");
  const title = $("review-side-rail-title");
  const summary = $("review-side-rail-summary");
  const list = $("review-side-rail-list");
  activeGameEventIndex = -1;
  activeGamePlayIndex = -1;
  clearGameEventSelection();
  clearGamePlaySelection();
  if (!rail || !title || !summary || !list) return;
  list.querySelectorAll("img").forEach((img) => { img.src = ""; });

  const presentation = pluginPresentationForClip(clip);
  const reviewEnabled = gameReviewEnabledForClip(clip);
  const reviewSettings = gameReviewSettingsForClip(clip);
  const duration = clip && Number.isFinite(clip.duration_s)
    ? clip.duration_s
    : (clip && clip.markers && Number.isFinite(clip.markers.duration_s) ? clip.markers.duration_s : 0);
  const group = typeof activeGroup === "function" ? activeGroup() : null;
  const railModel = PlayerCore.resolveReviewRail(clip, {
    activeGroup: group,
    reviewEnabled,
    reviewSettings,
    presentation,
    duration,
    markers: clipMatchEventMarkers(clip),
    plays: clipPlays(clip),
    data_dragon: presentation && presentation.data_dragon,
    proxyUrl: typeof reviewProxyUrlForClip === "function"
      ? reviewProxyUrlForClip(clip)
      : undefined,
  });

  if (railModel.mode === "group") {
    renderGroupClipRail();
    return;
  }

  rail.classList.remove("group-clip-rail");
  if (railModel.mode === "none" || !railModel.items.length) {
    rail.dataset.railMode = "none";
    rail.hidden = true;
    rail.classList.remove("is-collapsed", "game-play-rail");
    if (toggle) toggle.hidden = true;
    title.textContent = "";
    summary.textContent = "";
    list.replaceChildren();
    gameEventRows = [];
    gamePlayRows = [];
    syncReviewSideRailLayout();
    return;
  }

  title.textContent = railModel.title;
  summary.textContent = railModel.summary;
  list.replaceChildren();
  gameEventRows = [];
  gamePlayRows = [];

  if (railModel.mode === "events") {
    rail.dataset.railMode = "events";
    rail.classList.remove("game-play-rail");
    if (toggle) toggle.hidden = false;
    railModel.items.forEach(({ marker, view }, index) => {
      const item = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.setAttribute("data-game-event-index", String(index));
      button.setAttribute("data-game-event-time", String(marker.t_s || 0));
      button.className = `marker-${view.category} game-event-row-${view.allegiance || "neutral"}`;
      const time = document.createElement("span");
      time.className = "game-event-time";
      time.textContent = fmtDur(marker.t_s || 0);
      button.title = markerDisplayLabel(marker, presentation);
      if (marker.pluginMarker) {
        button.title = `${time.textContent} ${view.text}`;
        button.setAttribute("aria-label", button.title);
      }
      if (view.layout === "duel" && view.actor && view.victim) {
        button.classList.add("game-event-duel");
        button.append(
          time,
          gameEventPortrait(view.actor),
          gameEventIcon(view, marker, presentation),
          gameEventPortrait(view.victim),
        );
      } else if (view.layout === "actor_event") {
        const icon = gameEventIcon(view, marker, presentation);
        icon.classList.add("game-event-objective-icon");
        button.classList.add("game-event-actor-event");
        if (view.actor) {
          button.append(
            time,
            gameEventPortrait(view.actor),
            icon,
          );
        } else if (view.victim) {
          button.append(time, gameEventPortrait(view.victim), icon);
        } else {
          const label = document.createElement("span");
          label.className = "game-event-label";
          label.textContent = view.text || markerEventText(marker, presentation);
          button.append(time, label, icon);
        }
      } else {
        const label = document.createElement("span");
        label.className = "game-event-label";
        label.textContent = view.text || markerEventText(marker, presentation);
        button.append(time, label);
      }
      button.addEventListener("click", () => {
        const markerTime = marker.t_s || 0;
        selectGameEvent(index, markerTime);
        seekTo(markerTime - MARKER_LEAD_S, { keepGameEventSelection: true });
        video.play().catch(() => syncPlayState());
      });
      gameEventRows.push(button);
      item.appendChild(button);
      list.appendChild(item);
    });
    rail.hidden = false;
    syncReviewSideRailLayout();
    setGameEventRailCollapsed(gameEventRailCollapsed);
    return;
  }

  // Intervals mode (native osu! plays or plugin_data v1 intervals).
  rail.dataset.railMode = "intervals";
  rail.classList.remove("is-collapsed");
  rail.classList.add("game-play-rail");
  if (toggle) toggle.hidden = true;
  railModel.items.forEach((entry, index) => {
    const item = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    button.setAttribute("data-game-play-index", String(index));
    button.setAttribute("data-game-play-time", String(entry.start || 0));
    button.title = entry.tooltip || entry.title;
    const thumbnail = document.createElement("span");
    thumbnail.className = "game-play-thumb";
    if (entry.coverUrl) {
      const image = document.createElement("img");
      image.src = entry.coverUrl;
      image.alt = "";
      image.loading = "lazy";
      image.decoding = "async";
      image.addEventListener("error", () => {
        image.remove();
        thumbnail.textContent = entry.fallbackThumb || "◆";
      }, { once: true });
      thumbnail.appendChild(image);
    } else {
      thumbnail.textContent = entry.fallbackThumb || "◆";
    }
    const text = document.createElement("span");
    text.className = "game-play-body";
    const playTitleEl = document.createElement("span");
    playTitleEl.className = "game-play-title";
    const song = document.createElement("span");
    song.className = "game-play-song";
    song.textContent = entry.title;
    playTitleEl.appendChild(song);
    if (entry.difficulty) {
      const difficulty = document.createElement("span");
      difficulty.className = "game-play-difficulty";
      difficulty.textContent = `[${entry.difficulty}]`;
      playTitleEl.appendChild(difficulty);
    }
    if (entry.mods) {
      const mods = document.createElement("span");
      mods.className = "game-play-mods";
      mods.textContent = entry.mods;
      playTitleEl.appendChild(mods);
    }
    if (entry.starRating) {
      const starRating = document.createElement("span");
      starRating.className = "game-play-stars";
      starRating.textContent = entry.starRating;
      playTitleEl.appendChild(starRating);
    }
    const meta = document.createElement("span");
    meta.className = "game-play-meta";
    meta.textContent = entry.meta || entry.time;
    text.append(playTitleEl, meta);
    if (entry.url) {
      const safeUrl = PlayerCore.safeExternalHttpsUrl(entry.url);
      if (safeUrl) {
        const linkBtn = document.createElement("button");
        linkBtn.type = "button";
        linkBtn.className = "plugin-external-link";
        linkBtn.textContent = "Open link";
        linkBtn.title = safeUrl;
        linkBtn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          invoke("open_plugin_external_url", { url: safeUrl }).catch((error) => {
            $("error").textContent = String(error);
          });
        });
        text.appendChild(linkBtn);
      }
    }
    button.append(thumbnail, text);
    button.addEventListener("click", () => {
      selectGamePlay(index, entry.start, entry.end);
      seekTo(entry.start, { keepGamePlaySelection: true });
      video.play().catch(() => syncPlayState());
    });
    button.addEventListener("contextmenu", (ev) => {
      showGamePlayContextMenu(ev, {
        title: entry.title,
        range: entry.exportRange,
      });
    });
    gamePlayRows.push(button);
    item.appendChild(button);
    list.appendChild(item);
  });
  rail.hidden = false;
  syncReviewSideRailLayout();
  syncGamePlayRail(video.currentTime || 0, { force: true });
}

function setGameEventRailCollapsed(collapsed) {
  gameEventRailCollapsed = Boolean(collapsed);
  const rail = $("review-side-rail");
  const toggle = $("review-side-rail-toggle");
  if (!rail) return;
  const collapsible = !rail.dataset || rail.dataset.railMode !== "intervals";
  rail.classList.toggle("is-collapsed", Boolean(collapsible && gameEventRailCollapsed));
  syncReviewSideRailLayout();
  if (toggle) {
    const policy = eventRailPolicy(currentClip);
    const subject = policy && policy.group ? policy.title : "match events";
    const label = `${gameEventRailCollapsed ? "Expand" : "Collapse"} ${subject}`;
    toggle.title = label;
    toggle.setAttribute("aria-label", label);
    toggle.setAttribute("aria-expanded", gameEventRailCollapsed ? "false" : "true");
  }
  if (!gameEventRailCollapsed) {
    syncGameEventRail(video.currentTime || 0, { force: true });
  }
}

function syncGameEventRail(currentTime = video.currentTime || 0, options = {}) {
  const rail = $("review-side-rail");
  if (!rail || rail.hidden || rail.classList.contains("is-collapsed")
      || rail.classList.contains("group-clip-rail")
      || (rail.dataset && rail.dataset.railMode && rail.dataset.railMode !== "events")) return;
  if (!gameEventRows.length) return;
  const markers = cachedMatchEventMarkers();
  const selectedIndex = selectedGameEventIndexForTime(currentTime);
  const next = gameEventActiveIndex(markers, currentTime, selectedIndex);
  if (next === activeGameEventIndex && !options.force) return;
  if (next !== activeGameEventIndex) setReviewItemActive(gameEventRows[activeGameEventIndex], false);
  activeGameEventIndex = next;
  const row = gameEventRows[next];
  setReviewItemActive(row, true);
  if (!dragging) row?.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function setReviewItemActive(item, active) {
  if (!item) return;
  item.classList.toggle("active", active);
  item.setAttribute("aria-current", String(active));
}

function syncGamePlayRail(currentTime = video.currentTime || 0, options = {}) {
  const rail = $("review-side-rail");
  const railVisible = Boolean(
    rail
    && !rail.hidden
    && (!rail.dataset || !rail.dataset.railMode || rail.dataset.railMode === "intervals")
  );
  const hasTimelineBlocks = typeof timelinePlayBlocks !== "undefined" && timelinePlayBlocks.size > 0;
  if (!railVisible && !hasTimelineBlocks) return;
  const selectedIndex = selectedGamePlayIndexForTime(currentTime, options);
  const next = playActiveIndex(normalizedReviewPlays(), currentTime, selectedIndex, true);
  if (next === activeGamePlayIndex && next === activeTimelinePlayIndex && !options.force) return;
  if (railVisible && next !== activeGamePlayIndex) setReviewItemActive(gamePlayRows[activeGamePlayIndex], false);
  if (next !== activeTimelinePlayIndex) {
    setReviewItemActive(timelinePlayBlocks.get(activeTimelinePlayIndex), false);
    activeTimelinePlayIndex = next;
  }
  activeGamePlayIndex = next;
  setReviewItemActive(timelinePlayBlocks.get(next), true);
  if (railVisible) {
    const row = gamePlayRows[next];
    setReviewItemActive(row, true);
    if (!dragging) row?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }
}

function metadataIconFallbackText(value) {
  const letters = String(value || "").match(/[A-Za-z0-9]/g) || [];
  return (letters.slice(0, 2).join("").toUpperCase() || "?").slice(0, 2);
}

function renderMetadataIcon(entry, className) {
  const icon = document.createElement("span");
  icon.className = className;
  icon.title = entry.value || "";
  icon.setAttribute("aria-label", entry.value || "Metadata icon");
  if (entry.asset) {
    const img = document.createElement("img");
    img.src = entry.asset;
    img.alt = entry.value || "";
    img.addEventListener("error", () => {
      img.remove();
      icon.textContent = metadataIconFallbackText(entry.value || entry.assetKey);
    }, { once: true });
    icon.appendChild(img);
  } else {
    icon.textContent = metadataIconFallbackText(entry.value || entry.assetKey);
  }
  return icon;
}

function renderMetadataIconList(group) {
  const layout = group.layout === "stack" ? "stack" : "row";
  const list = document.createElement("div");
  list.className = `game-metadata-icons layout-${layout}`;
  list.setAttribute("aria-label", group.label || "Metadata icons");
  for (const entry of group.items || []) {
    list.appendChild(renderMetadataIcon(entry, "game-metadata-icon"));
  }
  return list;
}

function renderMetadataFieldNode(entry, typeClass) {
  const item = document.createElement("div");
  item.className = `game-metadata-field ${typeClass}`;
  if (entry.label) {
    const label = document.createElement("strong");
    label.textContent = entry.label;
    item.appendChild(label);
  }
  const value = document.createElement("span");
  value.textContent = entry.value;
  item.appendChild(value);
  if (entry.secondary) {
    const secondary = document.createElement("small");
    secondary.textContent = entry.secondary;
    item.appendChild(secondary);
  }
  return item;
}

function renderGameMetadataPanel(clip = currentClip) {
  const panel = $("game-metadata-panel");
  const fieldsRoot = $("game-metadata-fields");
  if (!clip) {
    panel.hidden = true;
    fieldsRoot.replaceChildren();
    return;
  }
  const presentation = pluginPresentationForClip(clip);
  const metadataPanel = metadataPanelPolicy(clip);
  const groups = PlayerCore.resolveMetadataGroups(clip, presentation, {
    reviewEnabled: gameReviewEnabledForClip(clip),
    groupMode: Boolean(activeGroupName),
    data_dragon: presentation && presentation.data_dragon,
    proxyUrl: typeof reviewProxyUrlForClip === "function"
      ? reviewProxyUrlForClip(clip)
      : undefined,
  });
  if (!metadataPanel || !metadataPanel.enabled || !groups.length) {
    panel.hidden = true;
    fieldsRoot.replaceChildren();
    return;
  }
  fieldsRoot.replaceChildren();
  for (const group of groups) {
    if (group.type === "portrait") {
      const portrait = document.createElement("div");
      portrait.className = "game-metadata-portrait";
      portrait.title = group.value || "";
      if (group.asset) {
        const img = document.createElement("img");
        img.src = group.asset;
        img.alt = group.value || "";
        img.addEventListener("error", () => {
          img.remove();
          portrait.textContent = String(group.value || "?").slice(0, 2).toUpperCase();
        }, { once: true });
        portrait.appendChild(img);
      } else {
        portrait.textContent = String(group.value || "?").slice(0, 2).toUpperCase();
      }
      fieldsRoot.appendChild(portrait);
      if (group.secondary) {
        fieldsRoot.appendChild(renderMetadataFieldNode({
          label: "",
          value: group.value || "",
          secondary: group.secondary,
        }, "portrait-meta"));
      }
      continue;
    }
    if (group.type === "icon_strip") {
      fieldsRoot.appendChild(renderMetadataIconList(group));
      continue;
    }
    if (group.type === "stats" || group.type === "key_values") {
      for (const entry of group.items || []) {
        fieldsRoot.appendChild(renderMetadataFieldNode(entry, group.type));
      }
      continue;
    }
    if (group.type === "partial_notice") {
      fieldsRoot.appendChild(renderMetadataFieldNode(group, "partial_notice"));
    }
  }
  panel.hidden = false;
}
