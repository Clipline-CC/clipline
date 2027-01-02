// Run with: node --test apps/clipline-app/tests/league_combo.test.cjs
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const ui = name => fs.readFileSync(path.join(__dirname, "../ui", name), "utf8");
test("every spell key has exactly one editable Q/W/E/R row, including champion aliases", () => {
  const spells = vm.runInNewContext(ui("league-spells.js") + "; LeagueSpells");
  const aliases = {monkeyking: "wukong", nunu: "nunuwillump", renata: "renataglasc"};
  const keys = new Set(Object.keys(spells).map(k => aliases[k] || k));
  const csv = fs.readFileSync(path.join(__dirname, "../league-abilities.csv"), "utf8").trim().split(/\r?\n/);
  assert.equal(csv.shift(), "Champion,Q,W,E,R");
  for (const row of csv) {
    const cells = row.split(",");
    assert.equal(cells.length, 5, row);
    assert.ok(keys.delete(cells[0].toLowerCase().replace(/[^a-z0-9]/g, "")), row);
  }
  assert.deepEqual([...keys], []);
});
const scripts = ["presentation-core.js", "player-core.js", "league-combo.js", "review-clips.js", "cloud-core.js", "cloud.js"]
  .map(ui).join("\n") + "\nthis.combo = LeagueCombo; this.core = PlayerCore;";
const tick = () => new Promise(r => setImmediate(r));
test("a charge beginning before the block still schedules its release block", () => {
  const p = player();
  const clip = local([press(9.6, "w")], "charge.mp4", "Galio");
  clip.combo_lookback_s = 2.75;
  p.open({path: clip.path, has_combo: true}, 12.25);
  p.update(clip, {0: {calibrated: true, casts: []}, 1: {calibrated: true, casts: [press(12.1, "w")]}});
  assert.deepEqual(p.visible(), ["W"]);
  assert.equal(p.requests.length, 0);
});
const press = (t_s, action = "q") => ({t_s, action});
const local = (inputs, p = "local.mp4", champ = "") => ({
  path: p, duration_s: 120,
  markers: {league_inputs: inputs, ...(champ ? {player_summary: {champion_name: champ}} : {})},
});

function player() {
  const els = new Map(), requests = [], exports = [], uploads = [], errors = [], drawn = [], positions = [];
  function element(id) {
    const ls = {};
    const ctx = new Proxy({
      clearRect() { drawn.length = positions.length = 0; },
      drawImage(c, ...a) { if (id === "combo-strip") { drawn.push(c.badge); positions.push(a[4]); } },
      fillText(t) { el.badge = t; },
      getImageData() { return {data: [42]}; },
    }, {get: (o, k) => o[k] ?? (() => {})});
    const el = {
      style: {}, dataset: {}, textContent: "", checked: false, disabled: false,
      getContext: () => ctx, setAttribute() {}, replaceChildren() {},
      addEventListener(n, f) { ls[n] = f; },
      click() { return ls.click(); },
      change(v) { this.checked = v; ls.change(); },
    };
    return el;
  }
  const $ = id => els.get(id) ?? (els.set(id, element(id)), els.get(id));
  let time = 0;
  const env = {
    $, video: element("video"), document: {createElement: element}, ResizeObserver: class { observe() {} },
    LeagueSpells: {}, pluginPresentationForClip: () => null, reviewProxyUrlForClip: () => "",
    reviewPlayheadTime: () => time, btoa, setTimeout: fn => setImmediate(fn),
    captureForegroundWork: () => ({}), reviewSourceGeneration: 1,
    reviewAsyncWorkStillCurrent: () => false, isForegroundWorkCurrent: () => false,
    clearError() {}, setDeckStatus() {}, afterNextPaint: tick, flushAudioSelectionSave() {},
    clipsCache: [], invalidateLocalClipsRefresh() {},
    currentSettings: {cloud: {connected_user_id: "alice", credential_target: "test"}},
    clipAudioTracks: () => [], setNotice() {}, setError(e) { errors.push(e); }, renderClips() {},
    invoke(name, args) {
      if (name === "upload_clip_to_cloud") { uploads.push(args.request); return new Promise(() => {}); }
      if (name === "export_clip") { exports.push(args); return Promise.resolve({path: "out.mp4"}); }
      assert.ok(["league_casts", "update_combo_analysis", "get_clip_markers"].includes(name));
      return new Promise((resolve, reject) => requests.push({...(name === "league_casts" ? {} : {name}), ...args, resolve, reject}));
    },
  };
  vm.runInNewContext(scripts, env);
  return {
    $, requests, exports, positions, video: env.video, mode: $("show-combo"), core: env.core,
    display: (corner, percent) => env.combo.setDisplay(corner, percent),
    visible: () => $("combo-strip").hidden ? [] : [...drawn],
    open(c, t = 0) { time = t; env.currentClip = c; env.combo.open(c); },
    rename(path) {
      const playhead = env.reviewPlayheadTime;
      vm.runInNewContext(ui("review-player.js"), env);
      Object.assign(env, {
        reviewPlayheadTime: playhead, reviewOpenGeneration: 1,
        resolveClipCardTitle: clip => ({title: clip.path}), fmtMegabytes: () => "", clipDuration: () => 120,
        replaceClipInCache() {}, renderReviewSideRail() {}, renderGameMetadataPanel() {}, renderPlayBlocks() {}, renderMarkers() {},
        clipsCache: [{path: env.currentClip.path, has_combo: true, markers: {league_inputs: []}}],
      });
      return env.applyRenamedClip(env.currentClip, {path}, true);
    },
    seek(t) { time = t; env.combo.paint(t); },
    update(c, b, older) { env.currentClip = c; env.combo.update(c, b, older); },
    progress: v => env.combo.progress(v),
    async finish(i, casts = [], calibrated = true) { requests[i].resolve({casts, calibrated}); await tick(); },
    export: (options = {button: $("export-clip")}) => env.exportRangeAsClip(0, 5, options),
    uploads, errors,
    upload(clip, bulk = false) {
      env.uploadDialogClip = clip;
      $("upload-title").value = "Replay";
      $("upload-description").value = "";
      $("upload-visibility").value = "private";
      if (bulk) env.uploadClipToCloud(clip, {title: "Batch", visibility: "private"});
      else env.submitUploadDialog();
      return tick();
    },
    confirmUpload() {
      env.submitUploadDialog();
      return tick();
    },
  };
}

test("resizing a paused combo preserves the corner and reuses saved casts", () => {
  const p = player(), clip = local([press(1)]);
  Object.assign(p.video, {videoWidth: 1600, videoHeight: 900, clientWidth: 800, clientHeight: 600});
  p.open({path: clip.path, has_combo: true}, 1.5);
  p.update(clip, {0: {calibrated: true, casts: [press(1)]}});
  const style = p.$("combo-strip").style;
  assert.equal(style.width, "272px");
  for (const percent of [50, 75, 100, 125]) {
    p.display("bottom_right", percent);
    assert.equal(parseFloat(style.width), 272 * percent / 100);
    assert.equal(style.right, "9.6px");
    assert.equal(style.bottom, "90.75px");
    assert.deepEqual(p.visible(), ["Q"]);
  }
  Object.assign(p.video, {videoWidth: 3200, videoHeight: 800});
  p.display("top_left", 75);
  assert.equal(style.width, "108px"); // Height-limited ultrawide video.
  assert.equal(p.requests.length, 0);
});

test("saved checkpoints render in all corners without decoding", async () => {
  const p = player();
  Object.assign(p.video, {videoWidth: 1600, videoHeight: 900, clientWidth: 800, clientHeight: 600});
  const clip = local([press(1), press(1.1, "w"), press(61, "e")]);
  p.open({path: clip.path, has_combo: true}, 1.6);
  p.update(clip, {0: {calibrated: true, casts: [press(1), press(1.1, "w")]}, 5: {calibrated: true, casts: [press(61.1, "e")]}});
  for (const c of ["top_right", "bottom_right", "top_left", "bottom_left"]) {
    p.display(c);
    const right = c.endsWith("right"), top = c.startsWith("top"), s = p.$("combo-strip").style;
    assert.equal(s[right ? "right" : "left"], "9.6px");
    assert.equal(s[top ? "top" : "bottom"], "90.75px");
    assert.deepEqual(p.visible(), ["Q", "W"]);
    assert.deepEqual(p.positions, right ? [401, 480] : [17, 96]);
  }
  p.seek(61.3);
  assert.deepEqual(p.visible(), ["E"]);
  assert.equal(p.requests.length, 0);
});

test("older casts stay usable through seeking and refresh only on request", async () => {
  const p = player(), clip = local([press(1), press(1.1, "w"), press(61)]);
  const button = p.$("update-combo");
  p.open({path: clip.path, has_combo: true}, 1.5);
  p.update(clip, {0: {calibrated: true, casts: [press(1)]}}, true);
  assert.equal(button.hidden, false);
  assert.deepEqual(p.visible(), ["Q"]);
  p.seek(61.1);
  assert.deepEqual(p.visible(), []);
  p.seek(1.5);
  assert.equal(p.requests.length, 0);
  button.click();
  button.click();
  assert.equal(button.disabled, true);
  assert.equal(p.requests.length, 1);
  assert.equal(p.requests[0].name, "update_combo_analysis");
  assert.equal(p.requests[0].path, clip.path);
  assert.deepEqual(p.visible(), ["Q"]);
  p.requests[0].resolve({0: {calibrated: true, casts: [press(1.1, "w")]}});
  await tick();
  assert.equal(button.hidden, true);
  assert.equal(p.mode.checked, true);
  assert.deepEqual(p.visible(), ["W"]);
});

test("early confirmation keeps the dialog open until this replay's combo choice is ready", async () => {
  const p = player();
  const clip = {...local([press(1, "q")]), has_combo: true};
  p.open(clip); // The gallery can still hold stale inputs while get_clip_markers runs.
  await p.upload(clip);
  assert.equal(p.uploads.length, 0);
  assert.match(p.$("upload-dialog-status").textContent, /combo details/i);
  await p.confirmUpload(); // A missing or failed detail response isn't an opt-out either.
  assert.equal(p.uploads.length, 0);
  p.update(local([press(1, "w")]), {0: {calibrated: true, casts: [press(1, "w")]}});
  await p.confirmUpload();
  assert.equal(p.uploads.length, 1);
  assert.deepEqual(Object.keys(p.uploads[0].comboTiles), ["w"]);
});

test("unchecking Combo after gallery details load allows a plain upload", async () => {
  const p = player(), clip = {...local([press(1)]), has_combo: true};
  p.open(clip);
  p.update(clip, {0: {calibrated: true, casts: [press(1)]}});
  p.mode.change(false);
  await p.upload(clip);
  assert.equal(p.uploads.length, 1);
  assert.equal(p.uploads[0].comboTiles, null);
});

for (const checked of [true, false]) {
  test(`renaming a reviewed replay reloads its details and keeps Combo ${checked ? "on" : "off"}`, async () => {
    const p = player(), clip = {...local([press(1)]), has_combo: true};
    p.open(clip);
    p.update(clip, {0: {calibrated: true, casts: [press(1)]}});
    p.mode.change(checked);
    const renamed = p.rename("renamed.mp4");
    await p.upload(renamed);
    assert.equal(p.uploads.length, 0);
    const request = p.requests.find(r => r.name === "get_clip_markers");
    assert.equal(request.path, renamed.path);
    request.resolve({markers: clip.markers, combo_blocks: {0: {calibrated: true, casts: [press(1)]}}});
    await tick();
    await p.confirmUpload();
    assert.equal(p.uploads.length, 1);
    assert.equal(p.uploads[0].path, renamed.path);
    assert.equal(!!p.uploads[0].comboTiles, checked);
  });
}

test("direct upload snapshots the updated replay's Combo choice before switching clips", async () => {
  const p = player(), clip = local([press(1, "w")], "old.mp4");
  p.open({path: clip.path, has_combo: true}, 1.1);
  p.update(clip, {0: {calibrated: true, casts: []}}, true);
  const update = p.$("update-combo").click();
  p.requests[0].resolve({0: {calibrated: true, casts: [press(1, "w")]}});
  await update;
  assert.deepEqual(p.visible(), ["W"]);
  const uploading = p.upload(clip);
  p.open(local([press(1, "r")], "other.mp4"));
  await uploading;
  assert.equal(p.uploads[0].path, "old.mp4");
  assert.deepEqual(Object.keys(p.uploads[0].comboTiles), ["w"]);
  assert.equal("league_inputs" in p.uploads[0], false);
});

test("an in-progress update cannot silently upload the previous checkpoint", async () => {
  const p = player(), clip = local([press(1)]);
  p.open({path: clip.path, has_combo: true});
  p.update(clip, {0: {calibrated: true, casts: []}}, true);
  const update = p.$("update-combo").click();
  await p.upload(clip);
  assert.equal(p.uploads.length, 0);
  assert.match(p.errors[0], /Wait for the combo update/);
  p.requests[0].resolve({0: {calibrated: true, casts: [press(1)]}});
  await update;
});

test("unchecked, unrelated and batch uploads don't inherit Review's combo strip", async () => {
  const p = player(), clip = local([press(1)]);
  p.open(clip);
  p.mode.change(false);
  await p.upload(clip);
  p.mode.change(true);
  await p.upload(local([press(1, "e")], "other.mp4"));
  await p.upload(clip, true);
  assert.deepEqual(p.uploads.map(r => !!r.comboTiles), [false, false, false]);
});

test("a failed update can be retried and a late result cannot replace another clip", async () => {
  const p = player(), clip = local([press(1)]);
  const button = p.$("update-combo");
  p.open({path: clip.path, has_combo: true}, 1.5);
  p.update(clip, {0: {calibrated: true, casts: [press(1)]}}, true);
  button.click();
  p.requests[0].reject(new Error("private path"));
  await tick();
  assert.equal(button.disabled, false);
  assert.deepEqual(p.visible(), ["Q"]);
  button.click();
  const next = local([press(1, "e")], "next.mp4");
  p.open({path: next.path, has_combo: true}, 1.5);
  p.update(next, {0: {calibrated: true, casts: [press(1, "e")]}});
  p.requests[1].resolve({0: {calibrated: true, casts: [press(1)]}});
  await tick();
  assert.equal(button.hidden, true);
  assert.deepEqual(p.visible(), ["E"]);
});

test("old completion cannot hide a new job", async () => {
  const p = player();
  const box = p.$("combo-analysis"), bar = p.$("combo-analysis-bar");
  p.progress({name: "Rakan", phase: "running", done: 3, total: 8});
  assert.equal(box.hidden, false); assert.equal(bar.value, 3); assert.equal(bar.max, 8);
  p.progress({name: "Rakan", phase: "complete", done: 8, total: 8});
  assert.equal(p.$("combo-analysis-percent").textContent, "100%");
  p.progress({name: "Lee Sin", phase: "running", done: 0, total: 2});
  await tick();
  assert.equal(box.hidden, false);
  p.progress({phase: "idle"});
  assert.equal(box.hidden, true);
});

test("combo checkbox replaces the recording counter", () => {
  const html = ui("index.html");
  assert.match(html, /<input type="checkbox" id="show-combo" checked/);
  assert.doesNotMatch(html, /burn-combo|Burn in combo/i);
  assert.equal(html.includes("rail-combo"), false);
});

test("on-demand decoding loads the playhead before neighboring blocks", async () => {
  const p = player();
  p.open(local([press(11.7), press(12.1, "w"), press(24.5)]), 12.4);
  assert.equal(p.mode.ariaBusy, "true");
  await p.finish(0, [press(12.3, "w")]);
  assert.equal(p.mode.ariaBusy, "false");
  assert.deepEqual(p.requests.map(r => r.block), [1, 0]);
  await p.finish(1, [press(11.9)]);
  assert.deepEqual(p.visible(), ["Q", "W"]);
  assert.deepEqual(p.requests.map(r => r.block), [1, 0, 2]);
  await p.finish(2, [press(24.6)]);
});

test("failures hide private details and raw inputs", async () => {
  const p = player();
  p.open(local([press(1)]), 1.2);
  p.requests[0].reject(new Error("private path"));
  await tick();
  assert.deepEqual(p.visible(), []);
  assert.match(p.$("combo-status").textContent, /Analysis failed/);
  assert.doesNotMatch(p.$("combo-status").textContent, /private path/);
});

test("cloud clips skip analysis", () => {
  const p = player();
  p.open({...local([press(1)]), cloud: true}, 1);
  assert.equal(p.$("combo-toggle").hidden, true);
  assert.equal(p.requests.length, 0);
});

test("burn snapshots both Gnar forms before switching clips", async () => {
  const p = player();
  p.open(local([press(1, "q"), {...press(2, "w"), binding: "M4"}], "gnar.mp4", "Gnar"));
  const pending = p.export();
  p.mode.change(false);
  p.open(local([press(1, "e")], "other.mp4"));
  await pending;
  assert.deepEqual(Object.keys(p.exports[0].comboTiles).sort(), ["megaq", "megaw:M4", "q", "w:M4"]);
});

test("burn includes Lee Sin recast tiles", async () => {
  const p = player();
  p.open(local([press(1, "q")], "lee.mp4", "Lee Sin"));
  await p.export();
  assert.deepEqual(Object.keys(p.exports[0].comboTiles).sort(), ["q", "recastq"]);
});

test("burn includes all three Aatrox Q tiles", async () => {
  const p = player();
  p.open(local([press(1, "q"), press(2, "w")], "aatrox.mp4", "Aatrox"));
  await p.export();
  assert.deepEqual(Object.keys(p.exports[0].comboTiles).sort(), ["finalq", "q", "recastq", "w"]);
});

test("Combo applies to successive trims and group trims but excludes play exports", async () => {
  const p = player();
  p.open(local([press(1)]));
  await p.export();
  await p.export({group: "Highlights"});
  await p.export({includeMarkers: false, title: "Play"});
  assert.deepEqual(p.exports.map(e => !!e.comboTiles), [true, true, false]);
  p.mode.change(false);
  await p.export({group: "Highlights"});
  assert.equal("comboTiles" in p.exports[3], false);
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

test("Combo off skips burn-in and stops prefetch when a request finishes", async () => {
  const p = player();
  p.open(local([press(1), press(13)]),1.3);
  p.mode.change(false);
  await p.finish(0, [press(1.1)]);
  assert.deepEqual(p.visible(), []);
  assert.equal(p.requests.length, 1);
  await p.export();
  assert.equal("comboTiles" in p.exports[0], false);
  assert.equal("comboCasts" in p.exports[0], false);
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

test("seek drops queued work and stale results never paint at the new playhead", async () => {
  const p = player();
  p.open(local([press(1), press(15), press(61)]), 1.5);
  p.seek(61.5);
  assert.equal(p.requests.length, 1);
  await p.finish(0, [press(1.2)]);
  assert.deepEqual(p.visible(), []);
  assert.deepEqual(p.requests.map(r => r.block), [0,5]);
});

for (const retry of ["toggle", "seek"]) {
  test(`failed playhead retries once on ${retry} without a per-frame loop`, async () => {
    const p = player();
    p.open(local([press(1)]), 1.2);
    p.requests[0].reject(new Error("temporary"));
    await tick();
    p.seek(1.3);
    assert.equal(p.requests.length, 1);
    if (retry === "toggle") {
      p.mode.change(false);
      p.mode.change(true);
    } else {
      p.seek(61);
      p.seek(1.3);
    }
    assert.equal(p.requests.length, 2);
    assert.equal(p.mode.ariaBusy, "true");
    await p.finish(1, [press(1.1)]);
    assert.deepEqual(p.visible(), ["Q"]);
    assert.equal(p.$("combo-status").textContent, "");
  });
}

test("failed prefetch stays quiet and retries when the playhead enters its block", async () => {
  const p = player();
  p.open(local([press(13)]));
  p.requests[0].reject(new Error("private"));
  await tick();
  assert.equal(p.$("combo-status").textContent, "");
  p.seek(13.5);
  assert.deepEqual(p.requests.map(r => r.block), [1, 1]);
  assert.equal(p.mode.ariaBusy, "true");
  await p.finish(1, [press(13.1)]);
  assert.deepEqual(p.visible(), ["Q"]);
});

test("re-enabling retries failed carry without decoding the good playhead again", async () => {
  const p = player();
  p.open(local([press(11.7), press(12.1, "w")]), 12.4);
  await p.finish(0, [press(12.3, "w")]);
  p.requests[1].reject(new Error("temporary"));
  await tick();
  p.mode.change(false);
  p.mode.change(true);
  assert.deepEqual(p.requests.map(r => r.block), [1, 0, 0]);
  await p.finish(2, [press(11.9)]);
  assert.deepEqual(p.visible(), ["Q", "W"]);
});

test("unclear HUD results stay cached when Combo is re-enabled", async () => {
  const p = player();
  p.open(local([press(1)]), 1.2);
  await p.finish(0, [], false);
  p.mode.change(false);
  p.mode.change(true);
  assert.equal(p.requests.length, 1);
  assert.deepEqual(p.visible(), []);
});
