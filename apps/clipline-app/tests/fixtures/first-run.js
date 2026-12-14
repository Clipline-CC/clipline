// UI boundary only. The classic controllers under test supply the form,
// wizard, validation, selection and save behavior. Tauri never runs here.
class Element {
  constructor(tag, attrs = "") {
    this.tag = tag;
    this.children = [];
    this.dataset = {};
    this.style = { setProperty() {} };
    this.classList = { add() {}, remove() {}, toggle() {} };
    this.value = "";
    this.checked = this.disabled = this.hidden = false;
    for (const [, key, value] of attrs.matchAll(/([\w-]+)(?:="([^"]*)")?/g)) {
      this[key] = value ?? true;
    }
  }
  addEventListener(event, callback) { this[event] = callback; }
  setAttribute() {}
  removeAttribute() {}
  focus() {}
  blur() {}
  appendChild(child) { this.children.push(child); }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = children; }
  cloneNode() { return Object.assign(new Element(this.tag), this); }
  get options() { return this.children; }
  get selectedOptions() { return this.children.filter(e => e.value === this.value); }
  querySelectorAll(q) {
    return this.children.flatMap(e => [e, ...e.querySelectorAll("*")]).filter(e =>
      q === "*" || q === "." + e.className || q.split(", ").includes(e.tag)
      || q.startsWith(e.tag + "[type="));
  }
  querySelector(q) { return this.querySelectorAll(q)[0]; }
}

const fields = {};
for (const [, tag, attrs, id] of markup.matchAll(/<([\w-]+)\b([^>]*\bid="([^"]+)"[^>]*)>/g)) {
  fields[id] = new Element(tag, attrs);
}
for (const [, id, contents] of markup.matchAll(/<output[^>]* id="([^"]+)"[^>]*>([\s\S]*?)<\/output>/g)) {
  for (const [, tag] of contents.matchAll(/<(b|span|small)>/g)) fields[id].append(new Element(tag));
}
for (const [, id, options] of markup.matchAll(/<select[^>]* id="([^"]+)"[^>]*>([\s\S]*?)<\/select>/g)) {
  for (const [, attrs, label] of options.matchAll(/<option([^>]*)>([^<]+)/g)) {
    const option = new Element("option", attrs);
    option.textContent = label;
    fields[id].append(option);
    if (option.selected || fields[id].children.length === 1) fields[id].value = option.value;
  }
}

const shell = new Element("div");
const pluginInputs = () => fields["first-run-supported-games"].querySelectorAll("input");
const document = {
  documentElement: new Element("html"),
  createElement: tag => new Element(tag),
  getElementById: id => fields[id],
  querySelectorAll: q => q.startsWith("[data-first-run-plugin]")
    ? pluginInputs().filter(e => !q.includes("checked") || e.checked) : [],
  querySelector: q => q === ".app" ? shell
    : q.startsWith("[data-first-run-plugin=") ? pluginInputs().find(e => q.includes('"' + e.dataset.firstRunPlugin + '"')) : null,
};
const calls = [];
const candidates = [];
const window = {
  addEventListener() {},
  __TAURI__: {
    core: {
      async invoke(name, payload) {
        calls.push(name);
        if (name === "detect_installed_games") return candidates;
        if (name === "save_settings") return save(payload.settings);
        if (name === "set_recording") return payload.recording;
        throw Error(name);
      },
    },
    event: {},
    window: { getCurrentWindow: () => ({}) },
  },
};
let submitted;
let save = s => (submitted = s);
const field = id => fields["first-run-" + id];
async function click(id) {
  const button = field(id);
  if (button.disabled || button.hidden) throw Error("Unavailable button " + id);
  await button.click();
}
async function manualReview() {
  await click("start-setup");
  for (let step = 0; step < 3; step++) await click("next");
}
function start(replay, overrides = {}, plugins = [{ id: "test", name: "Demo" }]) {
  // Exclude unrelated library, playback and native UI effects.
  globalThis.settingsOpen = false;
  gamePlugins = plugins;
  audioDevices = { inputs: [], outputs: [] };
  Object.assign(globalThis, {
    gameIconEl: () => new Element("img"),
    ensureDisplaysLoaded: async () => true, ensureAudioDevicesLoaded: async () => true,
    readCloudSettings: () => currentSettings.cloud, fillCloudSettings() {}, updateHotkeyLabels() {},
    endAllHotkeyCaptures() {}, syncHotkeyCapturePause() {}, renderClips() {},
    syncUploadClipButton() {}, applyTimelineEditorPreference() {}, renderRegionEditor() {},
    updateGameDetectionStatus() {}, updateCaptureStatus() {}, toggleSettings() {},
    refresh: async () => true, setError(e) { throw Error(e); },
  });
  fillSettings({
    ...defaults,
    media_dir: "C:\\Videos\\Clipline", hotkey: "F6", bookmark_hotkey: "F7",
    capture_mode: "primary_monitor", output_resolution: "1080p",
    disk_quota_gb: 10, replay_window_s: 30, fps: 60, ...overrides,
  });
  openFirstRunSetup(currentSettings, replay).catch(e => { failure = String(e); });
}
let failure = "";
let finished = false;
