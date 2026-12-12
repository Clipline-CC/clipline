// Run with node --test apps/clipline-app/tests/league_combo.test.cjs.
// Exercise the shipped scripts with controlled IPC completions and no media or network.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const ui = name => fs.readFileSync(path.join(__dirname, "../ui", name), "utf8");
const scripts = ["presentation-core.js", "player-core.js", "league-combo.js", "review-clips.js"]
  .map(ui).join("\n") + "\nthis.combo = LeagueCombo; this.core = PlayerCore;";
const tick = () => new Promise(resolve => setImmediate(resolve));
const press = (t_s, action = "q") => ({t_s, action});
const local = (inputs, path = "local.mp4") => ({path, markers: {league_inputs: inputs}, duration_s: 120});

function player() {
  const elements = new Map(), requests = [], exports = [], drawn = [];
  function element(id) {
    const listeners = {};
    const ctx = new Proxy({
      clearRect() { drawn.length = 0; },
      drawImage(canvas) { if (id === "combo-strip") drawn.push(canvas.badge); },
      fillText(text) { el.badge = text; },
      getImageData() { return {data: [42]}; },
    }, {get: (o, key) => o[key] ?? (() => {})});
    const el = {
      style: {}, dataset: {}, textContent: "", checked: false, disabled: false,
      getContext: () => ctx, setAttribute() {},
      addEventListener(name, fn) { listeners[name] = fn; },
      blur() { this.blurred = true; },
      fire(name) { listeners[name]?.(); },
      change(value) { this.value = value; listeners.change(); },
    };
    return el;
  }
  const $ = id => {
    if (!elements.has(id)) elements.set(id, element(id));
    return elements.get(id);
  };
  let time = 0;
  const env = {
    $, video: element("video"), document: {createElement: element}, ResizeObserver: class { observe() {} },
    LeagueSpells: {}, pluginPresentationForClip: () => null, reviewProxyUrlForClip: () => "",
    reviewPlayheadTime: () => time, btoa, setTimeout: fn => setImmediate(fn),
    captureForegroundWork: () => ({}), reviewSourceGeneration: 1,
    reviewAsyncWorkStillCurrent: () => false, isForegroundWorkCurrent: () => false,
    clearError() {}, setDeckStatus() {}, afterNextPaint: tick, flushAudioSelectionSave() {},
    clipsCache: [], invalidateLocalClipsRefresh() {},
    invoke(name, args) {
      if (name === "export_clip") {
        exports.push(args);
        return Promise.resolve({path: "out.mp4"});
      }
      assert.equal(name, "league_casts");
      return new Promise((resolve, reject) => requests.push({...args, resolve, reject}));
    },
  };
  vm.runInNewContext(scripts, env);
  return {
    $, requests, exports, mode: $("combo-mode"), burn: $("burn-combo"), core: env.core,
    visible: () => $("combo-strip").hidden ? [] : [...drawn],
    open(clip, t = 0) { time = t; env.currentClip = clip; env.combo.open(clip); },
    seek(t) { time = t; env.combo.paint(t); },
    update(clip) { env.currentClip = clip; env.combo.update(clip); },
    async finish(i, casts = [], calibrated = true) {
      requests[i].resolve({casts, calibrated});
      await tick();
    },
    export: (button = $("export-clip")) => env.exportRangeAsClip(0, 5, {button}),
  };
}

test("the native combo dropdown defaults to Casts and describes the fallback", () => {
  const html = ui("index.html");
  const select = html.match(/<select id="combo-mode"[^>]*>[\s\S]*?<\/select>/)?.[0] || "";
  assert.match(select, /aria-describedby="combo-help combo-status"/);
  assert.match(select, /value="casts" selected>Casts \(beta\)/);
  assert.match(select, /value="inputs">Inputs/);
  assert.match(select, /value="off">Off/);
  assert.match(html, /id="combo-status" role="status"/);
});

test("pointer selection returns shortcuts to the player while keyboard selection retains focus", () => {
  const p = player();
  p.open(local([press(1)]));
  p.mode.fire("pointerdown");
  p.mode.fire("keydown");
  p.mode.change("inputs");
  assert.ok(!p.mode.blurred);
  p.mode.fire("pointerdown");
  p.mode.change("casts");
  assert.equal(p.mode.blurred, true);
});

test("only visible cooldown onsets draw in Casts, even during a seek", async () => {
  const p = player();
  p.open(local([press(1), press(1.1)]), 1.1);
  assert.equal(p.mode.value, "casts");
  assert.deepEqual(p.visible(), []);
  await p.finish(0, [press(1.3), press(1.4, "w")]);
  assert.deepEqual(p.visible(), []);
  p.seek(1.5);
  assert.deepEqual(p.visible(), ["Q"]);
  p.seek(1.2);
  assert.deepEqual(p.visible(), []);
  p.mode.change("inputs");
  assert.deepEqual(p.visible(), ["Q", "Q"]);
});

test("current, previous carry, then next run serially and reuse the open clip cache", async () => {
  const p = player();
  p.open(local([press(11.7), press(12.1, "w"), press(24.5)]), 12.4);
  const blocks = () => p.requests.map(r => r.block);
  assert.deepEqual(blocks(), [1]);
  await p.finish(0, [press(12.3,"w")]);
  assert.deepEqual(blocks(), [1,0]);
  await p.finish(1, [press(11.9)]);
  assert.deepEqual(p.visible(), ["Q","W"]);
  assert.deepEqual(blocks(), [1,0,2]);
  await p.finish(2, [press(24.6)]);
  p.seek(24.7);
  p.seek(12.5);
  assert.deepEqual(blocks(), [1,0,2]);
});

test("skip empty windows with inclusive lower and exclusive upper input padding", () => {
  for (const [input, expected] of [[11.399,0],[11.4,1],[24.049,1],[24.05,2]]) {
    const p = player();
    p.open(local([press(input)]), 17);
    assert.equal(p.requests[0].block, expected);
  }
  const p = player();
  p.open(local([press(100)]), 12);
  assert.equal(p.requests.length, 0);
});

test("seek drops queued work and stale results never paint at the new playhead", async () => {
  const p = player();
  p.open(local([press(1), press(15), press(61)]), 1.5);
  p.seek(61.5);
  assert.equal(p.requests.length, 1);
  await p.finish(0, [press(1.2)]);
  assert.deepEqual(p.visible(), []);
  assert.deepEqual(p.requests.map(r => r.block), [0,5]);
});

test("switching clips waits for the old request and discards its response", async () => {
  const p = player();
  p.open(local([press(1)]), 1.5);
  p.open(local([press(1)],"new.mp4"), 1.5);
  assert.equal(p.requests.length, 1);
  await p.finish(0, [press(1.2)]);
  assert.deepEqual(p.visible(), []);
  assert.equal(p.requests[1].path, "new.mp4");
  assert.deepEqual(Object.keys(p.requests[1]).sort(), ["block","path","reject","resolve"]);
});

for (const failure of ["uncalibrated", "error"]) {
  test(failure + " offers Inputs without exposing presses or retrying each frame", async () => {
    const p = player();
    p.open(local([press(1)]), 1.2);
    if (failure === "error") p.requests[0].reject(new Error("private path"));
    else p.requests[0].resolve({calibrated: false, casts: [press(1)]});
    await tick();
    p.seek(1.3);
    assert.equal(p.requests.length, 1);
    assert.deepEqual(p.visible(), []);
    assert.match(p.$("combo-status").textContent, /Inputs/);
    assert.doesNotMatch(p.$("combo-status").textContent, /private path/);
    p.mode.change("inputs");
    assert.deepEqual(p.visible(), ["Q"]);
  });
}

test("Off clears burn and stops prefetch when a request finishes", async () => {
  const p = player();
  p.open(local([press(1), press(13)]),1.3);
  p.burn.checked = true;
  p.mode.change("off");
  await p.finish(0, [press(1.1)]);
  assert.equal(p.burn.disabled, true);
  assert.equal(p.burn.checked, false);
  assert.deepEqual(p.visible(), []);
  assert.equal(p.requests.length, 1);
  await p.export();
  assert.equal("comboTiles" in p.exports[0], false);
  assert.equal("comboCasts" in p.exports[0], false);
});

test("cloud clips never request analysis or opt into burn-in", async () => {
  const p = player();
  p.open({...local([press(1)]), cloud: true},1);
  assert.equal(p.$("combo-toggle").hidden, true);
  assert.equal(p.requests.length,0);
  assert.deepEqual(p.visible(), []);
});

test("Casts burn snapshots mode and every raw tile before async export", async () => {
  const p = player();
  p.open(local([press(1), {...press(2,"w"),binding:"M4"}]));
  p.burn.checked = true;
  const pending = p.export();
  p.mode.change("inputs");
  p.open(local([press(1,"e")],"other.mp4"));
  await pending;
  assert.equal(p.exports[0].comboCasts, true);
  assert.deepEqual(Object.keys(p.exports[0].comboTiles), ["q","w:M4"]);
  assert.deepEqual(Object.keys(p.exports[0]).sort(), ["comboCasts","comboTiles","endS","includeMarkers","path","startS"]);
});

test("Inputs burn is explicit and unrelated exports carry no combo fields", async () => {
  const p = player();
  p.open(local([press(1)]));
  p.mode.change("inputs");
  p.burn.checked = true;
  await p.export(null);
  assert.equal("comboTiles" in p.exports[0], false);
  const pending = p.export();
  p.mode.change("casts");
  await pending;
  assert.deepEqual(Object.keys(p.exports[1].comboTiles), ["q"]);
  assert.equal("comboCasts" in p.exports[1], false);
});


test("identical late marker details reuse pending analysis and preserve controls", async () => {
  const p = player();
  p.open(local([press(1)]), 1.5);
  p.update(local([press(1)]));
  await p.finish(0, [press(1.1)]);
  assert.equal(p.requests.length, 1);
  assert.deepEqual(p.visible(), ["Q"]);
  p.mode.change("inputs");
  p.burn.checked = true;
  p.update(local([press(1), press(1.2)]));
  assert.equal(p.mode.value, "inputs");
  assert.equal(p.burn.checked, true);
  assert.deepEqual(p.visible(), ["Q", "Q"]);
});

test("closing and reopening even the same path starts with a fresh Casts cache", async () => {
  const p = player();
  const clip = local([press(1)]);
  p.open(clip, 1.4);
  await p.finish(0, [press(1.2)]);
  p.mode.change("inputs");
  p.open(null);
  p.open(clip, 1.4);
  assert.equal(p.mode.value, "casts");
  assert.equal(p.requests.length, 2);
  assert.deepEqual(p.visible(), []);
});

test("prefetch failure stays quiet until its block is visible", async () => {
  const p = player();
  p.open(local([press(13)]));
  p.requests[0].reject(new Error("private"));
  await tick();
  assert.equal(p.$("combo-status").textContent, "");
  p.seek(13.5);
  assert.match(p.$("combo-status").textContent, /Inputs/);
  p.seek(33);
  assert.equal(p.$("combo-status").textContent, "");
});

test("a final input near EOF cannot start a decoder beyond the clip", async () => {
  const p = player();
  p.open({...local([press(11.9)]), duration_s: 12}, 11.95);
  await p.finish(0);
  assert.deepEqual(p.requests.map(r => r.block), [0]);
});

test("a calibrated empty result never substitutes the recorded presses", async () => {
  const p = player();
  p.open(local([press(1)]), 1.5);
  await p.finish(0);
  assert.deepEqual(p.visible(), []);
  p.mode.change("inputs");
  assert.deepEqual(p.visible(), ["Q"]);
  p.mode.change("casts");
  assert.deepEqual(p.visible(), []);
  assert.equal(p.requests.length, 1);
});
