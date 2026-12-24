const { app, BrowserWindow, dialog, globalShortcut, ipcMain, Menu, net, Notification, protocol, session, Tray } = require('electron');
const { execFile } = require('node:child_process');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { promisify } = require('node:util');
const { startRecorder } = require('./recorder.cjs');
const { mediaResponse } = require('./media.cjs');

const root = path.join(__dirname, '../apps/clipline-app');
const ui = path.join(root, 'ui');
const icon = path.join(root, 'icons/icon.ico');
const home = 'clipline://app/index.html';
const csp = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' clipline-media: clipline-img: data:; media-src 'self' clipline-media:; object-src 'none'; base-uri 'none'; frame-src 'none'; form-action 'none'";
const internal = new Set(['quit', 'window_changed', 'shortcut_pressed', 'media_path', 'image_response']);
let recorder, tray, mainWindow;
let ready = false, pendingOpen = false, quitting = false;

app.setAppUserModelId('io.clipline.electron');
// Match the native profile root even when a test launch redirects APPDATA.
app.setPath('userData', path.join(process.env.APPDATA || app.getPath('appData'), 'Clipline-Electron'));
protocol.registerSchemesAsPrivileged(['clipline', 'clipline-img', 'clipline-media'].map(scheme => ({
  scheme, privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, stream: scheme === 'clipline-media' },
})));

function registerProtocols() {
  protocol.handle('clipline', async request => {
    const url = new URL(request.url);
    const file = path.resolve(ui, '.' + decodeURIComponent(url.pathname));
    if (url.host !== 'app' || !file.startsWith(ui + path.sep) || request.method !== 'GET') {
      return new Response(null, { status: 403 });
    }
    const response = await net.fetch(pathToFileURL(file).href);
    const headers = new Headers(response.headers);
    headers.set('Content-Security-Policy', csp);
    return new Response(response.body, { status: response.status, headers });
  });
  protocol.handle('clipline-media', request => mediaResponse(request, recorder.invoke));
  protocol.handle('clipline-img', async request => {
    if (request.method !== 'GET') return new Response(null, { status: 405 });
    const image = await recorder.invoke('image_response', { url: request.url });
    return new Response(Buffer.from(image.body, 'base64'), {
      status: image.status,
      headers: { 'Content-Type': image.contentType, 'Cache-Control': image.cacheControl,
        'Access-Control-Allow-Origin': 'clipline://app', 'X-Content-Type-Options': 'nosniff' },
    });
  });
}

function trusted(event) {
  return mainWindow && event.sender === mainWindow.webContents &&
    event.senderFrame === mainWindow.webContents.mainFrame && event.senderFrame.url === home;
}

ipcMain.handle('clipline:invoke', async (event, command, args) => {
  if (!trusted(event) || typeof command !== 'string' || internal.has(command)) return { error: 'Forbidden command' };
  try { return { value: await recorder.invoke(command, args) }; }
  catch (error) { return { error: error.message }; }
});
ipcMain.on('clipline:window', (event, action) => {
  if (!trusted(event)) return;
  if (action === 'close') mainWindow.close();
  if (action === 'toggleMaximize') mainWindow.isMaximized() ? mainWindow.unmaximize() : mainWindow.maximize();
});

function run(command, args) {
  if (!quitting) recorder.invoke(command, args).catch(error => dialog.showErrorBox('Clipline', error.message));
}

function enterTray() {
  // Pass only Chromium processes, never the recorder or its encoder children.
  const shellProcesses = app.getAppMetrics()
    .filter(({ type }) => type === 'Browser' || type === 'GPU' || type === 'Utility')
    .map(({ pid, creationTime }) => [pid, Math.floor(creationTime)]);
  run('window_changed', { mode: 'destroyed', shellProcesses });
}

function openWindow() {
  if (quitting) return;
  if (!ready) { pendingOpen = true; return; }
  if (mainWindow) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
    return;
  }
  const win = mainWindow = new BrowserWindow({
    title: 'Clipline', icon, width: 1200, height: 760, minWidth: 960, minHeight: 640,
    frame: false, show: false, backgroundColor: '#101114',
    webPreferences: { preload: path.join(__dirname, 'preload.cjs'), contextIsolation: true, sandbox: true, nodeIntegration: false },
  });
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', event => event.preventDefault());
  win.webContents.on('render-process-gone', (_, details) => {
    if (!quitting && !win.isDestroyed()) {
      win.destroy();
      dialog.showErrorBox('Clipline', `The interface stopped (${details.reason}). Reopen Clipline from the tray.`);
    }
  });
  win.once('ready-to-show', () => win.show());
  win.on('minimize', () => run('window_changed', { mode: 'taskbar' }));
  win.on('restore', () => run('window_changed', { mode: 'foreground' }));
  win.on('close', async event => {
    if (quitting) return;
    event.preventDefault();
    try {
      const settings = await recorder.invoke('get_settings');
      if (win.isDestroyed()) return;
      if (settings.close_to_tray) win.destroy();
      else app.quit();
    } catch (error) { if (!quitting) dialog.showErrorBox('Clipline', error.message); }
  });
  win.on('closed', () => {
    mainWindow = null;
    if (!quitting) enterTray();
  });
  run('window_changed', { mode: 'foreground' });
  win.loadURL(home).catch(error => {
    if (!win.isDestroyed()) {
      win.destroy();
      dialog.showErrorBox('Cannot open Clipline', error.message);
    }
  });
}

function updateMenu(saveLabel) {
  tray.setContextMenu(Menu.buildFromTemplate([
    { label: 'Open Clipline', click: openWindow },
    { label: saveLabel, click: () => run('save_replay') },
    { label: 'Open Diagnostics Folder', click: () => run('open_diagnostics_folder') },
    { label: 'Quit', click: () => app.quit() },
  ]));
}

const powershell = path.join(process.env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
function ps(script, env = {}) {
  return promisify(execFile)(powershell, ['-NoProfile', '-NonInteractive', '-Command', script], {
    windowsHide: true, env: { ...process.env, ...env },
  });
}

async function shell(action, value) {
  switch (action) {
    case 'ready':
      ready = true;
      tray = new Tray(icon);
      tray.setToolTip('Clipline — replay buffer');
      tray.on('click', openWindow);
      updateMenu(value.saveLabel);
      if (!value.startInTray || pendingOpen) openWindow();
      else enterTray();
      return;
    case 'saveLabel': return updateMenu(value);
    case 'open': return openWindow();
    case 'minimize': return value ? mainWindow?.destroy() : mainWindow?.minimize();
    case 'notify':
      if (!mainWindow?.isFocused()) new Notification({ title: value.title, body: value.message, icon }).show();
      return;
    case 'windowHandle':
      if (!mainWindow) throw new Error('Clipline window closed');
      return Number(mainWindow.getNativeWindowHandle().readBigUInt64LE());
    case 'registerShortcut':
      if (!globalShortcut.register(value, () => run('shortcut_pressed', { shortcut: value }))) {
        throw new Error(`${value} is in use by another application`);
      }
      return;
    case 'unregisterShortcut': return globalShortcut.unregister(value);
    case 'isRegistered': return globalShortcut.isRegistered(value);
    case 'autostart': {
      const options = { name: 'Clipline', path: process.execPath, args: ['--autostart'] };
      if (value !== null) app.setLoginItemSettings({ ...options, openAtLogin: value });
      // openAtLogin only checks the AppUserModelID. launchItems is filtered
      // by executable path and includes our shared, explicitly named Run entry.
      return app.getLoginItemSettings(options).launchItems.some(item =>
        item.scope === 'user' && item.name === options.name && item.enabled);
    }
    case 'elevate': {
      const args = `${app.isPackaged ? '' : `"${app.getAppPath()}" `}--wait-for-clipline=${process.pid}:`;
      await ps(`$ErrorActionPreference='Stop'; $started=(Get-Process -Id ${process.pid}).StartTime.ToFileTimeUtc(); Start-Process -FilePath $env:CLIPLINE_EXE -ArgumentList ($env:CLIPLINE_ARGS + $started) -Verb RunAs`,
        { CLIPLINE_EXE: process.execPath, CLIPLINE_ARGS: args });
      return true;
    }
    default: throw new Error(`Unknown shell request ${action}`);
  }
}

app.on('window-all-closed', () => { /* recording continues from the tray */ });
app.on('before-quit', event => {
  if (!recorder) return;
  event.preventDefault();
  if (quitting) return;
  quitting = true;
  globalShortcut.unregisterAll();
  recorder.stop();
});

async function start() {
  const args = process.argv.slice(app.isPackaged ? 1 : 2);
  const parent = args.find(arg => /^--wait-for-clipline=\d+:\d+$/.test(arg));
  if (parent) {
    const [pid, started] = parent.split('=')[1].split(':');
    await ps(`$ErrorActionPreference='Stop'; $p=Get-Process -Id ${pid} -ErrorAction SilentlyContinue; if ($p -and $p.StartTime.ToFileTimeUtc() -eq ${started}) { $p.WaitForExit() }`);
  }
  if (!app.requestSingleInstanceLock()) return app.quit();
  app.on('second-instance', (_, argv) => { if (!argv.includes('--autostart')) openWindow(); });
  await app.whenReady();
  Menu.setApplicationMenu(null);
  session.defaultSession.setPermissionRequestHandler((_, __, callback) => callback(false));
  registerProtocols();
  const executable = app.isPackaged
    ? path.join(process.resourcesPath, 'target/release/clipline-recorder.exe')
    : path.join(__dirname, '../target/electron/debug/clipline-app.exe');
  if (args.includes('--updated')) args.push('--autostart');
  // Only the uninstaller may request native credential or recording cleanup.
  recorder = startRecorder(executable, args.filter(arg => arg !== '--uninstall-cleanup'), shell,
    (event, payload) => mainWindow?.webContents.send(`clipline:event:${event}`, payload),
    error => {
      recorder = null;
      quitting = true;
      if (error) dialog.showErrorBox('Clipline recorder stopped', error.message);
      app.quit();
    });
}

start().catch(error => { dialog.showErrorBox('Cannot start Clipline', error.message); app.quit(); });
