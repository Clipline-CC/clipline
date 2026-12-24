const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('clipline', {
  async invoke(command, args = {}) {
    const result = await ipcRenderer.invoke('clipline:invoke', command, args);
    if (result.error !== undefined) throw result.error;
    return result.value;
  },
  async listen(event, callback) {
    const listener = (_, payload) => callback({ event, payload });
    ipcRenderer.on(`clipline:event:${event}`, listener);
    return () => ipcRenderer.removeListener(`clipline:event:${event}`, listener);
  },
  convertFileSrc: path => `clipline-media://localhost/file?path=${encodeURIComponent(path)}`,
  appWindow: {
    close: () => ipcRenderer.send('clipline:window', 'close'),
    toggleMaximize: () => ipcRenderer.send('clipline:window', 'toggleMaximize'),
  },
});
