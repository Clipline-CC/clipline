// Both shells load the same classic controllers. Resolve the native bridge once,
// before player-core chooses the matching image proxy and the UI binds events.
var cliplineElectron = Boolean(window.clipline);
var { invoke, convertFileSrc, listen, appWindow } = window.clipline ?? {
  invoke: window.__TAURI__.core.invoke,
  convertFileSrc: window.__TAURI__.core.convertFileSrc,
  listen: window.__TAURI__.event.listen,
  appWindow: window.__TAURI__.window.getCurrentWindow(),
};
if (cliplineElectron) document.documentElement.dataset.shell = "electron";
