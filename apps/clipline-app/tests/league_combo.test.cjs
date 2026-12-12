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
  const elements = new Map(), requests = [], exports = [], drawn = [], positions = [];
  function element(id) {
    const listeners = {};
    const ctx = new Proxy({
      clearRect() { drawn.length = positions.length = 0; },
      drawImage(canvas, ...args) { if (id === "combo-strip") { drawn.push(canvas.badge); positions.push(args[4]); } },
      fillText(text) { el.badge = text; },
      getImageData() { return {data: [42]}; },
    }, {get: (o, key) => o[key] ?? (() => {})});
    const el = {
      style: {}, dataset: {}, textContent: "", checked: false, disabled: false,
      getContext: () => ctx, setAttribute() {},
      addEventListener(name, fn) { listeners[name] = fn; },
      blur() { this.blurred = true; },
      fire(name) { listeners[name]?.(); },
      change(checked) { this.checked = checked; listeners.change(); },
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
    $, requests, exports, positions, video: env.video, corner: value => env.combo.setCorner(value), mode: $("show-combo"), burn: $("burn-combo"), core: env.core,
    visible: () => $("combo-strip").hidden ? [] : [...drawn],
    open(clip, t = 0) { time = t; env.currentClip = clip; env.combo.open(clip); },
    seek(t) { time = t; env.combo.paint(t); },
    update(clip, blocks) { env.currentClip = clip; env.combo.update(clip, blocks); },
    progress(value) { env.combo.progress(value); },
    async finish(i, casts = [], calibrated = true) {
      requests[i].resolve({casts, calibrated});
      await tick();
    },
    export: (button = $("export-clip")) => env.exportRangeAsClip(0, 5, {button}),
  };
}

test("corners anchor visible icons inside letterboxing without reversing the sequence", () => {
  const p = player();
  Object.assign(p.video, {videoWidth: 1600, videoHeight: 900, clientWidth: 800, clientHeight: 600});
  const clip = local([press(1), press(1.1, "w")]);
  p.open({path: clip.path, has_combo: true}, 1.6);
  p.update(clip, {0:{calibrated:true, casts:clip.markers.league_inputs}});
  for (const corner of ["top_right", "bottom_right", "top_left", "bottom_left"]) {
    p.corner(corner);
    const right = corner.endsWith("right"), top = corner.startsWith("top");
    const style = p.$("combo-strip").style;
    assert.equal(style[right ? "right" : "left"], "9.6px");
    assert.equal(style[right ? "left" : "right"], "");
    assert.equal(style[top ? "top" : "bottom"], "90.75px");
    assert.equal(style[top ? "bottom" : "top"], "");
    assert.deepEqual(p.visible(), ["Q","W"]);
    assert.deepEqual(p.positions, right ? [401,480] : [17,96]);
  }
  assert.equal(p.requests.length, 0);
});

test("a restored clip can seek between saved blocks without a decoder request", () => {
  const p = player();
  const clip = local([press(1), press(61, "e")]);
  p.open({path:clip.path,has_combo:true}, 1.3);
  p.update(clip, {0:{calibrated:true, casts:[press(1.1)]},
    5:{calibrated:true, casts:[press(61.1,"e")]}});
  assert.deepEqual(p.visible(), ["Q"]);
  p.seek(61.3);
  assert.deepEqual(p.visible(), ["E"]);
  assert.equal(p.requests.length, 0);
  assert.equal(p.mode.ariaBusy, "false");
});

test("a partial checkpoint leaves missing sections available on demand", () => {
  const p = player();
  const clip = local([press(1), press(61, "e")]);
  p.update(clip, {0:{calibrated:false, casts:[]}});
  assert.equal(p.$("combo-status").textContent, "HUD unclear");
  p.seek(61.2);
  assert.deepEqual(p.requests.map(r => r.block), [5]);
});

test("analysis progress uses saved sections and old completion cannot hide a new clip", async () => {
  const p = player();
  const box = p.$("combo-analysis");
  const bar = p.$("combo-analysis-bar");
  p.progress({name:"Rakan", phase:"running", done:3, total:8});
  assert.equal(box.hidden, false);
  assert.equal(bar.value,3);
  assert.equal(bar.max,8);
  assert.match(p.$("combo-analysis-label").textContent,/Rakan/);
  p.progress({name:"Rakan",phase:"paused",done:3,total:8});
  assert.match(p.$("combo-analysis-label").textContent,/paused/i);
  p.progress({name:"Rakan",phase:"complete",done:8,total:8});
  assert.equal(p.$("combo-analysis-percent").textContent,"100%");
  p.progress({name:"Lee Sin",phase:"running",done:0,total:2});
  await tick();
  assert.equal(box.hidden,false);
  p.progress({phase:"idle"});
  assert.equal(box.hidden,true);
});

test("the combo checkbox enables cast detection without a raw inputs option", () => {
  const html = ui("index.html");
  assert.match(html, /<input type="checkbox" id="show-combo" checked/);
  assert.doesNotMatch(html, /combo-mode|Burn in inputs|try Inputs/);
  assert.match(html, /id="combo-status" role="status"/);
});

test("recording sidebar keeps the clip count without the combo counter", () => {
  assert.match(ui("index.html"), /id="rail-clips-count"/);
  for (const file of ["index.html", "main.js", "styles.css"]) {
    assert.equal(ui(file).includes("rail-combo"), false, file);
  }
});

test("Combo is busy only for playhead analysis and remains clickable", async () => {
  const p = player();
  p.open(local([press(1), press(13)]), 1.5);
  assert.equal(p.mode.ariaBusy, "true");
  assert.equal(p.mode.disabled, false);
  await p.finish(0, [press(1.1)]);
  assert.equal(p.requests[1].block, 1);
  assert.equal(p.mode.ariaBusy, "false");
  p.seek(13.2);
  assert.equal(p.mode.ariaBusy, "true");
  p.mode.change(false);
  assert.equal(p.mode.ariaBusy, "false");
  await p.finish(1);
  assert.equal(p.mode.ariaBusy, "false");
});

test("a stale clip completion cannot clear a new clip's busy state", async () => {
  const p = player();
  p.open(local([press(1)]));
  p.open(local([press(1)], "second.mp4"));
  await p.finish(0);
  assert.equal(p.mode.ariaBusy, "true");
  p.open(null);
  assert.equal(p.mode.ariaBusy, "false");
  await p.finish(1);
  assert.equal(p.mode.ariaBusy, "false");
});

test("re-enabling the checkbox reuses detected casts and never shows failed presses", async () => {
  const p = player();
  p.open(local([press(1), press(1.1)]), 1.5);
  await p.finish(0, [press(1.2)]);
  p.mode.change(false);
  assert.deepEqual(p.visible(), []);
  p.update(local([press(1), press(1.1)]));
  assert.equal(p.mode.checked, false);
  p.mode.change(true);
  assert.deepEqual(p.visible(), ["Q"]);
  assert.equal(p.requests.length, 1);
});

test("only visible cooldown onsets draw in Casts, even during a seek", async () => {
  const p = player();
  p.open(local([press(1), press(1.1)]), 1.1);
  assert.equal(p.mode.checked, true);
  assert.deepEqual(p.visible(), []);
  await p.finish(0, [press(1.3), press(1.4, "w")]);
  assert.deepEqual(p.visible(), []);
  p.seek(1.5);
  assert.deepEqual(p.visible(), ["Q"]);
  p.seek(1.2);
  assert.deepEqual(p.visible(), []);
  p.mode.change(false);
  assert.deepEqual(p.visible(), []);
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
  test(failure + " reports a warning without exposing presses or retrying each frame", async () => {
    const p = player();
    p.open(local([press(1)]), 1.2);
    if (failure === "error") p.requests[0].reject(new Error("private path"));
    else p.requests[0].resolve({calibrated: false, casts: [press(1)]});
    await tick();
    p.seek(1.3);
    assert.equal(p.requests.length, 1);
    assert.deepEqual(p.visible(), []);
    assert.equal(p.mode.ariaBusy, "false");
    assert.match(p.$("combo-status").textContent, /HUD unclear|Analysis failed/);
    assert.doesNotMatch(p.$("combo-status").textContent, /private path/);
    p.mode.change(false);
    assert.deepEqual(p.visible(), []);
  });
}

test("Off clears burn and stops prefetch when a request finishes", async () => {
  const p = player();
  p.open(local([press(1), press(13)]),1.3);
  p.burn.checked = true;
  p.mode.change(false);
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

test("Combo burn snapshots every tile before async export", async () => {
  const p = player();
  p.open(local([press(1), {...press(2,"w"),binding:"M4"}]));
  p.burn.checked = true;
  const pending = p.export();
  p.mode.change(false);
  p.open(local([press(1,"e")],"other.mp4"));
  await pending;
  assert.deepEqual(Object.keys(p.exports[0].comboTiles), ["q","w:M4"]);
  assert.deepEqual(Object.keys(p.exports[0]).sort(), ["comboTiles","endS","includeMarkers","path","startS"]);
});

test("Rakan Q can be buffered across a block boundary", () => {
  const p = player();
  const clip = local([press(10.90, "q")]);
  clip.markers.player_summary = {champion_name:"Rakan"};
  p.open(clip, 12);
  assert.equal(p.requests[0].block, 1);
});

test("Viktor E can start aiming in the previous block and appear at cooldown", async () => {
  const p = player();
  const clip = local([press(9.55, "e")]);
  clip.markers.player_summary = {champion_name:"Viktor"};
  p.open(clip, 12);
  assert.equal(p.requests[0].block, 1);
  await p.finish(0, [press(12.1, "e")]);
  assert.deepEqual(p.visible(), []);
  p.seek(12.2);
  assert.deepEqual(p.visible(), ["E"]);
});

test("Lee Sin stages keep distinct bound tiles in the player and export", async () => {
  const p = player();
  const clip = local([press(1), press(1.1,"w"), {...press(1.2,"e"), binding:"M4"}, press(1.3,"r")]);
  clip.markers.player_summary = {champion_name:"Lee Sin"};
  p.open(clip, 1.9);
  await p.finish(0, [press(1.1,"recastq"),press(1.2,"recastw"),{...press(1.4,"recaste"),binding:"M4"}]);
  assert.deepEqual(p.visible(), ["Q","W","M4"]);
  p.burn.checked = true;
  await p.export();
  assert.deepEqual(Object.keys(p.exports[0].comboTiles).sort(), ["e:M4","q","r","recaste:M4","recastq","recastw","w"]);
});

test("Lee Sin recasts resolve only their scoped second-stage art", () => {
  const {core} = player();
  const proxyUrl = url => core.imageProxyUrl(url, "fetch", "league_of_legends");
  for (const action of ["q","w","e"]) {
    const input = {...press(1,action),recast:true};
    const tile = core.comboTile(input,{champion_name:"Lee Sin"},{},{proxyUrl});
    assert.equal(tile.asset, proxyUrl("https://raw.communitydragon.org/latest/game/assets/characters/leesin/hud/icons2d/leesin"+action+"2.png"));
    assert.equal(tile.label,action.toUpperCase());
    assert.equal(core.comboTile(input,{champion_name:"Viktor"},{},{proxyUrl}).asset,"");
  }
});

test("Gnar keeps both forms and a delayed W through playback and export", async () => {
  const p = player();
  const clip = local([press(11.2), {...press(11.3,"w"),binding:"M4"}]);
  clip.markers.player_summary = {champion_name:"Gnar"};
  p.open(clip, 12.3);
  assert.equal(p.requests[0].block, 1);
  await p.finish(0, [{...press(12,"megaw"),binding:"M4"}]);
  await p.finish(1, [press(11.3,"megaq")]);
  assert.deepEqual(p.visible(), ["Q","M4"]);
  p.burn.checked = true;
  await p.export();
  assert.deepEqual(Object.keys(p.exports[0].comboTiles).sort(), ["megaq","megaw:M4","q","w:M4"]);
});

test("Mega Gnar uses the alternate icon through the scoped proxy only", () => {
  const {core} = player();
  const input = {...press(1,"e"), mega:true};
  const summary = {champion_name:"Gnar"};
  const proxyUrl = url => core.imageProxyUrl(url, "fetch", "league_of_legends");
  const tile = core.comboTile(input, summary, {}, {proxyUrl});
  assert.equal(tile.asset, proxyUrl("https://raw.communitydragon.org/latest/game/assets/characters/gnar/hud/icons2d/gnarbig_e.png"));
  assert.equal(tile.label, "E");
  assert.equal(core.comboTile(input, summary, {}, {}).asset, "");
  assert.equal(core.comboTile(input, {champion_name:"Ezreal"}, {}, {proxyUrl}).asset, "");
});

test("unrelated exports never receive combo artwork", async () => {
  const p = player();
  p.open(local([press(1)]));
  p.burn.checked = true;
  await p.export(null);
  assert.equal("comboTiles" in p.exports[0], false);
  assert.equal(p.burn.checked, true);
});

test("identical late marker details reuse pending analysis and preserve controls", async () => {
  const p = player();
  p.open(local([press(1)]), 1.5);
  p.update(local([press(1)]));
  await p.finish(0, [press(1.1)]);
  assert.equal(p.requests.length, 1);
  assert.deepEqual(p.visible(), ["Q"]);
  p.burn.checked = true;
  p.update(local([press(1), press(1.2)]));
  assert.equal(p.mode.checked, true);
  assert.equal(p.burn.checked, true);
  assert.deepEqual(p.visible(), []);
});

test("closing and reopening even the same path starts with a fresh Casts cache", async () => {
  const p = player();
  const clip = local([press(1)]);
  p.open(clip, 1.4);
  await p.finish(0, [press(1.2)]);
  p.mode.change(false);
  p.open(null);
  p.open(clip, 1.4);
  assert.equal(p.mode.checked, true);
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
  assert.match(p.$("combo-status").textContent, /HUD unclear|Analysis failed/);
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
  p.mode.change(false);
  assert.deepEqual(p.visible(), []);
  p.mode.change(true);
  assert.deepEqual(p.visible(), []);
  assert.equal(p.requests.length, 1);
});
