// Bottom-left playback strip. All motion uses media time, including after a seek.
const LeagueCombo = (() => {
  const size = 96;
  const strip = $("combo-strip");
  const show = $("show-combo");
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

  function paint(time) {
    if (!active) return;
    const sequence = show.checked ? PlayerCore.comboAt(active.inputs, time) : [];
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

  function open(clip) {
    const inputs = clip?.markers?.league_inputs;
    active = null;
    strip.hidden = true;
    show.checked = true;
    burn.checked = false;
    $("combo-toggle").hidden = $("combo-burn-option").hidden = !inputs?.length;
    if (!inputs?.length) return;
    // Sidecars can be imported. Bound canvas allocations before decoding art.
    const tokens = new Set();
    // A trim can inherit six still-visible presses, each less than 2s apart.
    let last = -12;
    for (const input of inputs) {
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
    const state = {tiles, inputs: []};
    active = state;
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
        if (active === state) paint(reviewPlayheadTime());
      }).catch(() => {}); // Offline or missing art keeps a readable keycap.
    }
    position();
    paint(reviewPlayheadTime());
  }

  // Snapshot the correct clip before the first asynchronous export step.
  function selection(clip) {
    if (!active || clip !== currentClip || !burn.checked) return null;
    burn.checked = false;
    const {tiles} = active;
    return async () => {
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
    };
  }

  show.addEventListener("change", () => paint(reviewPlayheadTime()));
  video.addEventListener("loadedmetadata", position);
  new ResizeObserver(position).observe(video);
  return {open, paint, selection};
})();
