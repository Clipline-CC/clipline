// Playback strip. All motion uses media time, including after a seek.
const LeagueCombo = (() => {
  const size = 96;
  const strip = $("combo-strip");
  const show = $("show-combo");
  const status = $("combo-status");
  let analyzing = false;
  const burn = $("burn-combo");
  let active = null;
  let right = false, top = false;

  function setCorner(corner) {
    right = corner === "top_right" || corner === "bottom_right";
    top = corner === "top_left" || corner === "top_right";
    position();
    if (active) paint(active.time);
  }

  function position() {
    if (!active || !video.videoWidth || !video.videoHeight) return;
    const scale = Math.min(video.clientWidth / video.videoWidth, video.clientHeight / video.videoHeight);
    const width = video.videoWidth * scale;
    const height = video.videoHeight * scale;
    strip.style.width = Math.min(width * .34, height * .72) + "px";
    strip.dataset.edge = top ? "top" : "bottom";
    strip.style[right ? "left" : "right"] = "";
    strip.style[top ? "bottom" : "top"] = "";
    strip.style[right ? "right" : "left"] = ((video.clientWidth - width) / 2 + width * .012) + "px";
    strip.style[top ? "top" : "bottom"] = ((video.clientHeight - height) / 2 + height * .035) + "px";
  }

  function tileCanvas(tile, image) {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d");
    const accent = tile.mega ? "#ff966e" : tile.recast ? "#ffd478" : tile.item ? "#caa6ff" : tile.summoner ? "#ffda78" : "#77f4dc";
    function box(x, y, w, h, r, fill) {
      ctx.beginPath();
      ctx.roundRect(x, y, w, h, r);
      ctx.fillStyle = fill;
      ctx.fill();
    }
    ctx.shadowColor = "#000e";
    ctx.shadowBlur = 5;
    ctx.lineJoin = ctx.lineCap = "round";
    ctx.strokeStyle = "#fff";
    ctx.lineWidth = 4;
    ctx.beginPath();
    ctx.moveTo(5, 38);
    ctx.lineTo(12, 45);
    ctx.lineTo(5, 52);
    ctx.stroke();
    box(20, 6, 74, 74, 16, "#09111bee");
    ctx.shadowBlur = 0;
    box(23, 9, 68, 68, 13, accent);
    box(25, 11, 64, 64, 11, "#12212e");
    ctx.textAlign = "center";
    if (image) {
      ctx.save();
      ctx.clip();
      ctx.drawImage(image, 25, 11, 64, 64);
      ctx.restore();
    } else {
      ctx.fillStyle = accent;
      ctx.font = "bold 38px Segoe UI";
      ctx.fillText(tile.name || tile.slotLabel, 57, 56, 60);
    }
    const badge = tile.label.replace("Ctrl+", "C+").replace("Shift+", "S+").replace("Alt+", "A+");
    const width = badge.length > 1 ? 74 : 34;
    box(57 - width / 2, 62, width, 31, 9, "#07111bf7");
    ctx.fillStyle = accent;
    ctx.font = "bold 23px Segoe UI";
    ctx.fillText(badge, 57, 85, width - 8);
    return canvas;
  }

  function message(text = "", warning = false) {
    if (status.textContent !== text) status.textContent = text;
    status.dataset.warning = String(warning);
  }

  let progressGeneration = 0;
  function progress(job) {
    const generation = ++progressGeneration;
    const box = $("combo-analysis");
    const label = $("combo-analysis-label");
    const bar = $("combo-analysis-bar");
    const phase = job?.phase;
    box.hidden = !job?.total || phase === "idle";
    if (box.hidden) return;
    const title = phase === "complete" ? "Combos ready" : phase === "paused" ? "Combo analysis paused"
      : phase === "failed" ? "Combo analysis incomplete" : "Analyzing combos";
    box.dataset.phase = phase;
    const text = title + " · " + job.name;
    if (label.textContent !== text) label.textContent = text;
    bar.max = job.total;
    bar.value = job.done;
    $("combo-analysis-percent").textContent = Math.floor(100 * job.done / job.total) + "%";
    if (phase === "complete" || phase === "failed") {
      setTimeout(() => { if (generation === progressGeneration) box.hidden = true; }, 3000);
    }
  }

  function remember(state, block, result) {
    if (result?.calibrated !== true || !Array.isArray(result.casts)) {
      state.cache.set(block, {casts: [], warning: "HUD unclear"});
      return;
    }
    const casts = [];
    for (const cast of result.casts) {
      if (!Number.isFinite(cast?.t_s) || cast.t_s < 0 || PlayerCore.comboCastBlock(cast.t_s) !== block) continue;
      const token = tokenFor(cast);
      if (state.tiles.has(token)) casts.push({t_s: cast.t_s, token});
    }
    state.cache.set(block, {casts: casts.sort((a, b) => a.t_s - b.t_s)});
  }

  // One decoder across clip changes. A seek replaces the desired window,
  // so a completed request can never resume an obsolete prefetch queue.
  async function analyze(state, block) {
    analyzing = true;
    try {
      const result = await invoke("league_casts", {path: state.path, block});
      if (active?.cache !== state.cache) return;
      remember(state, block, result);
    } catch {
      // Avoid leaking local paths or retrying a failed block on every frame.
      if (active?.cache === state.cache) state.cache.set(block, {casts: [], warning: "Analysis failed"});
    } finally {
      analyzing = false;
      if (active && show.checked) {
        syncWindow(active);
        paint(active.time);
      }
    }
  }

  function syncWindow(state) {
    const {block, wanted, cache} = state;
    const previous = cache.get(block - 1);
    const current = cache.get(block);
    state.casts = [...(previous?.casts || []), ...(current?.casts || [])];
    const pending = wanted.find(index => !cache.has(index));
    // Background prefetch should never dim a ready playhead.
    show.ariaBusy = String(pending === block);
    if (current?.warning) message(current.warning, true);
    else if (pending === block) message("Checking HUD…");
    else message();
    if (!analyzing && pending !== undefined) analyze(state, pending);
  }

  function paint(time) {
    if (!active || !Number.isFinite(time)) return;
    active.time = time;
    if (!show.checked) {
      strip.hidden = true;
      return;
    }
    const block = PlayerCore.comboCastBlock(time);
    if (active.block !== block) {
      active.block = block;
      active.wanted = PlayerCore.comboCastWindow(active.inputs, block, active.duration, active.champion);
      syncWindow(active);
    }
    const sequence = PlayerCore.comboAt(active.casts, time);
    strip.hidden = !sequence.length;
    if (strip.hidden) return;
    const age = time - sequence.at(-1).t_s;
    const ctx = strip.getContext("2d");
    ctx.clearRect(0, 0, strip.width, strip.height);
    ctx.globalAlpha = Math.min(1, (2 - age) / .28);
    const start = right ? (6 - sequence.length) * size : 0;
    sequence.forEach((input, i) => {
      const tile = active.tiles.get(input.token).canvas;
      const rise = 7 * (1 - Math.min(1, (time - input.t_s) / .14)) ** 2;
      const cut = i ? 0 : 17;
      ctx.drawImage(tile, cut, 0, size - cut, size, start + i * size + cut, rise, size - cut, size);
    });
  }

  function tokenFor(input) {
    const action = input.action === "item" ? "item-" + input.slot + "-" + input.id : input.action;
    return input.binding ? action + ":" + input.binding : action;
  }

  function syncControls() {
    show.ariaBusy = "false";
    burn.disabled = !active || !show.checked;
    if (burn.disabled) burn.checked = false;
    $("combo-burn-option").title = burn.disabled ? "Enable Combo to burn it into a clip."
      : "Permanently show detected casts in the new clip. The original stays unchanged.";
    message();
  }

  function open(clip, time = reviewPlayheadTime(), updating = false, saved = null) {
    const raw = clip?.path && !clip.cloud ? clip.markers?.league_inputs : null;
    const inputs = Array.isArray(raw) ? raw : [];
    const previous = updating ? active : null;
    active = null;
    strip.hidden = true;
    if (!previous || !inputs.length) {
      show.checked = true;
      burn.checked = false;
    }
    $("combo-toggle").hidden = $("combo-burn-option").hidden = !inputs.length;
    if (!inputs.length) return syncControls();
    // Sidecars can be imported. Bound canvas allocations before decoding art.
    const summary = clip.markers.player_summary;
    const champion = String(summary?.champion_name || "").toLowerCase();
    const lee = champion === "lee sin" || champion === "leesin";
    const tokens = new Map();
    // A trim can inherit six still-visible presses, each less than 2s apart.
    let last = -12;
    for (const input of inputs) {
      if (!Number.isFinite(input?.t_s) || !["q", "w", "e", "r", "d", "f", "item"].includes(input.action)) return open(null);
      if (input.binding && (typeof input.binding !== "string" || input.binding.length > 32)) return open(null);
      if (input.t_s < last || (input.action === "item" && (input.slot > 6 || !input.id))) {
        return open(null);
      }
      last = input.t_s;
      const token = tokenFor(input);
      if (tokens.has(token)) continue;
      tokens.set(token, input);
      // Export can start before playback has analyzed a form change.
      if (["q", "w", "e"].includes(input.action)) {
        if (champion === "gnar") tokens.set("mega" + token, {...input, mega: true});
        if (lee) tokens.set("recast" + token, {...input, recast: true});
      }
      if (tokens.size > 64) return open(null);
    }
    const options = {
      data_dragon: pluginPresentationForClip(clip)?.data_dragon,
      proxyUrl: reviewProxyUrlForClip(clip),
    };
    const tiles = new Map();
    const state = {
      path: clip.path, duration: clip.duration_s || clip.markers.duration_s,
      tiles, champion, inputs: inputs.map(input => ({t_s: input.t_s, token: tokenFor(input)})),
      casts: [], cache: new Map(), block: null, wanted: [], time,
    };
    active = state;
    syncControls();
    for (const [token, input] of tokens) {
      const tile = PlayerCore.comboTile(input, summary, LeagueSpells, options);
      const entry = {canvas: tileCanvas(tile), ready: null};
      tiles.set(token, entry);
      if (!tile.asset) continue;
      const image = new Image();
      image.crossOrigin = "anonymous";
      image.src = tile.asset;
      entry.ready = image.decode().then(() => {
        entry.canvas = tileCanvas(tile, image);
        if (active === state) paint(state.time);
      }).catch(() => {}); // Offline or missing art keeps a readable keycap.
    }
    // A detail response can add artwork without changing any press. Reuse
    // both completed and in-flight blocks only within this opening.
    if (previous?.path === state.path && previous.champion === champion
        && previous.inputs.length === state.inputs.length
        && state.inputs.every((input, i) => input.t_s === previous.inputs[i].t_s
          && input.token === previous.inputs[i].token)) {
      state.cache = previous.cache;
    }
    // Seed the playback cache before paint can launch any decoder requests.
    for (const [key, result] of Object.entries(saved || {})) {
      const block = Number(key);
      if (Number.isSafeInteger(block) && block >= 0) remember(state, block, result);
    }
    position();
    paint(time);
  }

  // Detail hydration can arrive after the user has toggled the checkbox.
  function update(clip, saved) {
    open(clip, reviewPlayheadTime(), true, saved);
  }

  // Snapshot the correct clip before the first asynchronous export step.
  function selection(clip) {
    if (!active || clip !== currentClip || clip.cloud || clip.path !== active.path
        || !burn.checked || burn.disabled || !show.checked) return null;
    burn.checked = false;
    const {tiles} = active;
    return {tiles: () => encodeTiles(tiles)};
  }

  async function encodeTiles(tiles) {
    await Promise.race([
      Promise.all([...tiles.values()].map(t => t.ready)),
      new Promise(resolve => setTimeout(resolve, 2000)),
    ]);
    const result = {};
    for (const [key, {canvas}] of tiles) {
      const pixels = canvas.getContext("2d").getImageData(0, 0, size, size).data;
      result[key] = btoa(String.fromCharCode(...pixels));
    }
    return result;
  }

  show.addEventListener("change", () => {
    if (!active) return;
    burn.checked = false;
    syncControls();
    active.block = null;
    paint(reviewPlayheadTime());
  });
  video.addEventListener("loadedmetadata", position);
  new ResizeObserver(position).observe(video);
  return {open, update, paint, selection, progress, setCorner};
})();
