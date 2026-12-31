// Playback combo strip synced to media time across seeks, trims and speed changes.
const LeagueCombo = (() => {
  const size = 96;
  const strip = $("combo-strip"), show = $("show-combo"), status = $("combo-status");
  const updateButton = $("update-combo"), updates = new Set();
  let analyzing = false, active = null, right = false, top = false, progressGen = 0;

  let sizePercent = 100;

  function setDisplay(corner, percent = 100) {
    sizePercent = percent;
    right = corner === "top_right" || corner === "bottom_right";
    top = corner === "top_left" || corner === "top_right";
    position();
    if (active) paint(active.time);
  }

  function position() {
    if (!active || !video.videoWidth || !video.videoHeight) return;
    const scale = Math.min(video.clientWidth / video.videoWidth, video.clientHeight / video.videoHeight);
    const w = video.videoWidth * scale, h = video.videoHeight * scale;
    strip.style.width = Math.min(w * .34, h * .72) * sizePercent / 100 + "px";
    strip.dataset.edge = top ? "top" : "bottom";
    strip.style[right ? "left" : "right"] = strip.style[top ? "bottom" : "top"] = "";
    strip.style[right ? "right" : "left"] = ((video.clientWidth - w) / 2 + w * .012) + "px";
    strip.style[top ? "top" : "bottom"] = ((video.clientHeight - h) / 2 + h * .035) + "px";
  }

  function tileCanvas(tile, image) {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d");
    const accent = tile.mega ? "#ff966e" : tile.recast || tile.stage ? "#ffd478" : tile.item ? "#caa6ff" : tile.summoner ? "#ffda78" : "#77f4dc";
    const box = (x, y, w, h, r, fill) => { ctx.beginPath(); ctx.roundRect(x, y, w, h, r); ctx.fillStyle = fill; ctx.fill(); };
    ctx.shadowColor = "#000e"; ctx.shadowBlur = 5; ctx.lineJoin = ctx.lineCap = "round";
    ctx.strokeStyle = "#fff"; ctx.lineWidth = 4;
    ctx.beginPath(); ctx.moveTo(5, 38); ctx.lineTo(12, 45); ctx.lineTo(5, 52); ctx.stroke();
    box(20, 6, 74, 74, 16, "#09111bee");
    ctx.shadowBlur = 0;
    box(23, 9, 68, 68, 13, accent);
    box(25, 11, 64, 64, 11, "#12212e");
    ctx.textAlign = "center";
    if (image) { ctx.save(); ctx.clip(); ctx.drawImage(image, 25, 11, 64, 64); ctx.restore(); }
    else { ctx.fillStyle = accent; ctx.font = "bold 38px Segoe UI"; ctx.fillText(tile.name || tile.slotLabel, 57, 56, 60); }
    const badge = tile.label.replace("Ctrl+", "C+").replace("Shift+", "S+").replace("Alt+", "A+");
    const bw = badge.length > 1 ? 74 : 34;
    box(57 - bw / 2, 62, bw, 31, 9, "#07111bf7");
    ctx.fillStyle = accent; ctx.font = "bold 23px Segoe UI"; ctx.fillText(badge, 57, 85, bw - 8);
    return canvas;
  }

  function message(text = "", warning = false) {
    if (status.textContent !== text) status.textContent = text;
    status.dataset.warning = String(warning);
  }

  function progress(job) {
    const gen = ++progressGen;
    const box = $("combo-analysis"), label = $("combo-analysis-label"), bar = $("combo-analysis-bar");
    const phase = job?.phase;
    box.hidden = !job?.total || phase === "idle";
    if (box.hidden) return;
    const title = phase === "complete" ? "Combos ready" : phase === "paused" ? "Combo analysis paused"
      : phase === "failed" ? "Combo analysis incomplete" : "Analyzing combos";
    box.dataset.phase = phase;
    const text = title + " · " + job.name;
    if (label.textContent !== text) label.textContent = text;
    bar.max = job.total; bar.value = job.done;
    $("combo-analysis-percent").textContent = Math.floor(100 * job.done / job.total) + "%";
    if (phase === "complete" || phase === "failed") {
      setTimeout(() => { if (gen === progressGen) box.hidden = true; }, 3000);
    }
  }

  const tokenFor = i => (i.action === "item" ? `item-${i.slot}-${i.id}` : i.action) + (i.binding ? ":" + i.binding : "");

  function remember(state, block, result) {
    if (result?.calibrated !== true || !Array.isArray(result.casts)) {
      state.cache.set(block, {casts: [], warning: "HUD unclear"});
      return;
    }
    const casts = result.casts
      .filter(c => Number.isFinite(c?.t_s) && c.t_s >= 0 && PlayerCore.comboCastBlock(c.t_s) === block && state.tiles.has(tokenFor(c)))
      .map(c => ({t_s: c.t_s, token: tokenFor(c)}))
      .sort((a, b) => a.t_s - b.t_s);
    state.cache.set(block, {casts});
  }

  async function analyze(state, block) {
    analyzing = true;
    try {
      const result = await invoke("league_casts", {path: state.path, block});
      if (active?.cache === state.cache) remember(state, block, result);
    } catch {
      if (active?.cache === state.cache) state.cache.set(block, {casts: [], warning: "Analysis failed", retry: true});
    } finally {
      analyzing = false;
      if (active && show.checked) { syncWindow(active); paint(active.time); }
    }
  }

  function syncWindow(state) {
    const {block, wanted, cache} = state;
    const cur = cache.get(block);
    state.casts = [...(cache.get(block - 1)?.casts || []), ...(cur?.casts || [])];
    const pending = state.outdated ? undefined : wanted.find(i => !cache.has(i));
    show.ariaBusy = String(pending === block);
    if (state.outdated && !cur && wanted.includes(block)) message("No saved casts here");
    else if (cur?.warning) message(cur.warning, true);
    else if (pending === block) message("Checking HUD…");
    else message();
    if (!analyzing && pending !== undefined) analyze(state, pending);
  }

  function paint(time) {
    if (!active || !Number.isFinite(time)) return;
    active.time = time;
    if (!show.checked) { strip.hidden = true; return; }
    const block = PlayerCore.comboCastBlock(time);
    if (active.block !== block) {
      // Retry a failed decode on re-entry or re-enable, never on each video frame.
      if (active.cache.get(block)?.retry) active.cache.delete(block);
      active.block = block;
      active.wanted = PlayerCore.comboCastWindow(active.inputs, block, active.duration, active.lookback);
      syncWindow(active);
    }
    const seq = PlayerCore.comboAt(active.casts, time);
    strip.hidden = !seq.length;
    if (strip.hidden) return;
    const ctx = strip.getContext("2d");
    ctx.clearRect(0, 0, strip.width, strip.height);
    ctx.globalAlpha = Math.min(1, (2 - (time - seq.at(-1).t_s)) / .28);
    const start = right ? (6 - seq.length) * size : 0;
    seq.forEach((input, i) => {
      const rise = 7 * (1 - Math.min(1, (time - input.t_s) / .14)) ** 2;
      const cut = i ? 0 : 17;
      ctx.drawImage(active.tiles.get(input.token).canvas, cut, 0, size - cut, size, start + i * size + cut, rise, size - cut, size);
    });
  }

  function syncUpdate() {
    updateButton.hidden = !active?.outdated;
    updateButton.disabled = updates.has(active?.path);
    updateButton.textContent = updateButton.disabled ? "Updating…" : active?.failed ? "Retry update" : "Update combos";
  }

  updateButton.addEventListener("click", async () => {
    if (!active?.outdated || updates.has(active.path)) return;
    const {path} = active;
    updates.add(path);
    syncUpdate();
    try {
      const blocks = await invoke("update_combo_analysis", {path});
      if (active?.path !== path || !active.outdated) return;
      active.outdated = false;
      active.cache = new Map();
      loadBlocks(active, blocks);
      active.block = null;
      paint(active.time);
    } catch {
      if (active?.path === path) active.failed = true;
    } finally {
      updates.delete(path);
      syncUpdate();
    }
  });

  function syncControls() {
    syncUpdate();
    show.ariaBusy = "false";
    message();
  }

  function open(clip, time = reviewPlayheadTime(), updating = false, saved = null, outdated = false) {
    // Combo details are refreshed on each open. Wait for the checkpoint before
    // requesting any blocks, even when the gallery still holds the old inputs.
    const raw = clip?.path && !clip.cloud && (updating || !clip.has_combo) ? clip.markers?.league_inputs : null;
    const inputs = Array.isArray(raw) ? raw : [];
    const prev = updating ? active : null;
    active = null; strip.hidden = true;
    // Detail refreshes (including a file rename) keep this Review's choice.
    if (!updating) show.checked = true;
    $("combo-toggle").hidden = !inputs.length;
    if (!inputs.length) return syncControls();
    const summary = clip.markers.player_summary;
    const champion = String(summary?.champion_name || "").toLowerCase();
    const tokens = new Map();
    let last = -12;
    for (const i of inputs) {
      if (!Number.isFinite(i?.t_s) || !["q", "w", "e", "r", "d", "f", "item"].includes(i.action)
          || (i.binding && (typeof i.binding !== "string" || i.binding.length > 32))
          || i.t_s < last || (i.action === "item" && (i.slot > 6 || !i.id))) return open(null);
      last = i.t_s;
      const tok = tokenFor(i);
      if (tokens.has(tok)) continue;
      tokens.set(tok, i);
      if (["q", "w", "e"].includes(i.action)) {
        if (champion === "gnar") tokens.set("mega" + tok, {...i, mega: true});
        if (champion === "lee sin" || champion === "leesin") tokens.set("recast" + tok, {...i, recast: true});
      }
      if (champion === "aatrox" && i.action === "q") {
        tokens.set("recast" + tok, {...i, stage: 2});
        tokens.set("final" + tok, {...i, stage: 3});
      }
      if (tokens.size > 64) return open(null);
    }
    const opts = {data_dragon: pluginPresentationForClip(clip)?.data_dragon, proxyUrl: reviewProxyUrlForClip(clip)};
    const tiles = new Map();
    const state = {
      path: clip.path, duration: clip.duration_s || clip.markers.duration_s, tiles, champion, outdated,
      lookback: clip.combo_lookback_s ?? 3,
      inputs: inputs.map(i => ({t_s: i.t_s, token: tokenFor(i)})), casts: [], cache: new Map(), block: null, wanted: [], time,
    };
    active = state;
    syncControls();
    for (const [tok, input] of tokens) {
      const tile = PlayerCore.comboTile(input, summary, LeagueSpells, opts);
      const entry = {canvas: tileCanvas(tile), ready: null};
      tiles.set(tok, entry);
      if (!tile.asset) continue;
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.src = tile.asset;
      entry.ready = img.decode().then(() => { entry.canvas = tileCanvas(tile, img); if (active === state) paint(state.time); }).catch(() => {});
    }
    if (!outdated && !prev?.outdated && prev?.path === state.path && prev.champion === champion && prev.inputs.length === state.inputs.length
        && state.inputs.every((x, i) => x.t_s === prev.inputs[i].t_s && x.token === prev.inputs[i].token)) {
      state.cache = prev.cache;
    }
    loadBlocks(state, saved);
    position(); paint(time);
  }

  function loadBlocks(state, saved) {
    for (const [k, res] of Object.entries(saved || {})) {
      const b = Number(k);
      if (Number.isSafeInteger(b) && b >= 0) remember(state, b, res);
    }
  }

  function selection(clip) {
    if (!active || clip !== currentClip || clip.cloud || clip.path !== active.path || !show.checked) return null;
    const {tiles} = active;
    return {
      tiles: async () => {
        if (updates.has(clip.path)) throw new Error("Wait for the combo update to finish and try again.");
        await Promise.race([Promise.all([...tiles.values()].map(t => t.ready)), new Promise(r => setTimeout(r, 2000))]);
        const res = {};
        for (const [k, {canvas}] of tiles) res[k] = btoa(String.fromCharCode(...canvas.getContext("2d").getImageData(0, 0, size, size).data));
        return res;
      },
    };
  }

  show.addEventListener("change", () => {
    if (!active) return;
    if (show.checked) {
      // Include failed prefetched blocks that may carry icons across a cut.
      for (const [block, entry] of active.cache) if (entry.retry) active.cache.delete(block);
    }
    syncControls();
    active.block = null;
    paint(reviewPlayheadTime());
  });
  video.addEventListener("loadedmetadata", position);
  new ResizeObserver(position).observe(video);
  return {
    open, update: (c, s, old) => open(c, reviewPlayheadTime(), true, s, old),
    hasDetails: path => active?.path === path,
    paint, selection, progress, setDisplay,
  };
})();
