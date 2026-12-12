// Bottom-left playback strip. All motion uses media time, including after a seek.
const LeagueCombo = (() => {
  const size = 96;
  const strip = $("combo-strip");
  const mode = $("combo-mode");
  const status = $("combo-status");
  let analyzing = false;
  const burn = $("burn-combo");
  let active = null;

  function position() {
    if (!active || !video.videoWidth || !video.videoHeight) return;
    const scale = Math.min(video.clientWidth / video.videoWidth, video.clientHeight / video.videoHeight);
    const width = video.videoWidth * scale;
    const height = video.videoHeight * scale;
    strip.style.width = Math.min(width * .34, height * .72) + "px";
    strip.style.left = ((video.clientWidth - width) / 2 + width * .012) + "px";
    strip.style.bottom = ((video.clientHeight - height) / 2 + height * .035) + "px";
  }

  function tileCanvas(tile, image) {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d");
    const accent = tile.item ? "#caa6ff" : tile.summoner ? "#ffda78" : "#77f4dc";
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

  // One decoder across clip changes. A seek replaces the desired window,
  // so a completed request can never resume an obsolete prefetch queue.
  async function analyze(state, block) {
    analyzing = true;
    try {
      const result = await invoke("league_casts", {path: state.path, block});
      if (active?.cache !== state.cache) return;
      if (result?.calibrated !== true || !Array.isArray(result.casts)) {
        state.cache.set(block, {casts: [], warning: "HUD unclear · try Inputs"});
        return;
      }
      const casts = [];
      for (const cast of result.casts) {
        if (!Number.isFinite(cast?.t_s) || cast.t_s < 0 || PlayerCore.comboCastBlock(cast.t_s) !== block) continue;
        const token = tokenFor(cast);
        if (state.tiles.has(token)) casts.push({t_s: cast.t_s, token});
      }
      state.cache.set(block, {casts: casts.sort((a, b) => a.t_s - b.t_s)});
    } catch {
      // Avoid leaking local paths or retrying a failed block on every frame.
      if (active?.cache === state.cache) state.cache.set(block, {casts: [], warning: "Analysis failed · try Inputs"});
    } finally {
      analyzing = false;
      if (active && mode.value === "casts") {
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
    if (current?.warning) message(current.warning, true);
    else if (pending === block) message("Checking HUD…");
    else message();
    if (!analyzing && pending !== undefined) analyze(state, pending);
  }

  function paint(time) {
    if (!active || !Number.isFinite(time)) return;
    active.time = time;
    if (mode.value === "off") {
      strip.hidden = true;
      return;
    }
    if (mode.value === "casts") {
      const block = PlayerCore.comboCastBlock(time);
      if (active.block !== block) {
        active.block = block;
        active.wanted = PlayerCore.comboCastWindow(active.inputs, block, active.duration);
        syncWindow(active);
      }
    }
    const source = mode.value === "inputs" ? active.inputs : active.casts;
    const sequence = PlayerCore.comboAt(source, time);
    strip.hidden = !sequence.length;
    if (strip.hidden) return;
    const age = time - sequence.at(-1).t_s;
    const ctx = strip.getContext("2d");
    ctx.clearRect(0, 0, strip.width, strip.height);
    ctx.globalAlpha = Math.min(1, (2 - age) / .28);
    sequence.forEach((input, i) => {
      const tile = active.tiles.get(input.token).canvas;
      const rise = 7 * (1 - Math.min(1, (time - input.t_s) / .14)) ** 2;
      const cut = i ? 0 : 17;
      ctx.drawImage(tile, cut, 0, size - cut, size, i * size + cut, rise, size - cut, size);
    });
  }

  function tokenFor(input) {
    const action = input.action === "item" ? "item-" + input.slot + "-" + input.id : input.action;
    return input.binding ? action + ":" + input.binding : action;
  }

  function syncControls() {
    const inputs = mode.value === "inputs";
    burn.disabled = !active || mode.value === "off";
    if (burn.disabled) burn.checked = false;
    $("combo-burn-label").textContent = burn.disabled ? "Burn in combo" : inputs ? "Burn in inputs" : "Burn in casts";
    $("combo-burn-option").title = burn.disabled ? "Choose Casts or Inputs to enable burn-in."
      : inputs ? "Permanently show all recorded presses in the new clip, including failed attempts."
      : "Recheck cooldowns and permanently show estimated casts in the new clip. This may take longer.";
    strip.setAttribute("aria-label", inputs ? "Recorded League inputs" : "Estimated League casts");
    message();
  }

  function open(clip, time = reviewPlayheadTime(), updating = false) {
    const raw = clip?.path && !clip.cloud ? clip.markers?.league_inputs : null;
    const inputs = Array.isArray(raw) ? raw : [];
    const previous = updating ? active : null;
    active = null;
    strip.hidden = true;
    if (!previous || !inputs.length) {
      mode.value = "casts";
      burn.checked = false;
    }
    $("combo-toggle").hidden = $("combo-burn-option").hidden = !inputs.length;
    if (!inputs.length) return syncControls();
    // Sidecars can be imported. Bound canvas allocations before decoding art.
    const tokens = new Set();
    // A trim can inherit six still-visible presses, each less than 2s apart.
    let last = -12;
    for (const input of inputs) {
      if (!Number.isFinite(input?.t_s) || !["q", "w", "e", "r", "d", "f", "item"].includes(input.action)) return open(null);
      if (input.binding && (typeof input.binding !== "string" || input.binding.length > 32)) return open(null);
      if (input.t_s < last || (input.action === "item" && (input.slot > 6 || !input.id))) {
        return open(null);
      }
      last = input.t_s;
      tokens.add(tokenFor(input));
      if (tokens.size > 64) return open(null);
    }
    const summary = clip.markers.player_summary;
    const options = {
      data_dragon: pluginPresentationForClip(clip)?.data_dragon,
      proxyUrl: reviewProxyUrlForClip(clip),
    };
    const tiles = new Map();
    const state = {
      path: clip.path, duration: clip.duration_s || clip.markers.duration_s,
      tiles, inputs: [], casts: [], cache: new Map(), block: null, wanted: [], time,
    };
    active = state;
    syncControls();
    for (const input of inputs) {
      const token = tokenFor(input);
      state.inputs.push({t_s: input.t_s, token});
      if (tiles.has(token)) continue;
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
    if (previous?.path === state.path && previous.inputs.length === state.inputs.length
        && state.inputs.every((input, i) => input.t_s === previous.inputs[i].t_s
          && input.token === previous.inputs[i].token)) {
      state.cache = previous.cache;
    }
    position();
    paint(time);
  }

  // Detail hydration can arrive after the user has changed the dropdown.
  function update(clip) {
    open(clip, reviewPlayheadTime(), true);
  }

  // Snapshot the correct clip before the first asynchronous export step.
  function selection(clip) {
    if (!active || clip !== currentClip || clip.cloud || clip.path !== active.path
        || !burn.checked || burn.disabled || mode.value === "off") return null;
    burn.checked = false;
    const {tiles} = active;
    return {casts: mode.value === "casts", tiles: () => encodeTiles(tiles)};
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

  // Keep arrow navigation native, but release focus after a mouse choice
  // so the next I/O keystroke can set a trim boundary.
  let pointerSelection = false;
  mode.addEventListener("pointerdown", () => { pointerSelection = true; });
  mode.addEventListener("keydown", () => { pointerSelection = false; });
  mode.addEventListener("blur", () => { pointerSelection = false; });
  mode.addEventListener("change", () => {
    if (pointerSelection) {
      pointerSelection = false;
      mode.blur();
    }
    if (!active) return;
    burn.checked = false;
    syncControls();
    active.block = null;
    paint(reviewPlayheadTime());
  });
  video.addEventListener("loadedmetadata", position);
  new ResizeObserver(position).observe(video);
  return {open, update, paint, selection};
})();
