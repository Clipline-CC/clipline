const { spawn } = require('node:child_process');
const { createInterface } = require('node:readline');

function startRecorder(executable, args, onShell, onEvent, onExit) {
  const child = spawn(executable, args, {
    windowsHide: true,
    stdio: ['pipe', 'pipe', 'inherit'],
    env: {
      ...process.env,
      CLIPLINE_ELECTRON_VERSION: process.versions.electron,
      CLIPLINE_ELECTRON_PID: String(process.pid),
    },
  });
  const pending = new Map();
  let nextId = 0;
  let stopping = false;
  const send = message => child.stdin.write(JSON.stringify(message) + '\n');

  function invoke(command, args = {}) {
    if (stopping) return Promise.reject(new Error('Clipline is closing'));
    return new Promise((resolve, reject) => {
      const id = ++nextId;
      pending.set(id, { resolve, reject });
      send({ id, command, args });
    });
  }

  async function receive(line) {
    const message = JSON.parse(line);
    if (message.id !== undefined) {
      const call = pending.get(message.id);
      pending.delete(message.id);
      if (message.error !== undefined) call?.reject(new Error(message.error));
      else call?.resolve(message.value);
    } else if (message.event) {
      onEvent(message.event, message.payload);
    } else if (message.shell && !stopping) {
      try {
        const value = await onShell(message.shell, message.payload);
        if (message.request && !stopping) send({ reply: message.request, value: value ?? null });
      } catch (error) {
        if (!message.request) throw error;
        if (!stopping) send({ reply: message.request, error: error.message });
      }
    }
  }

  createInterface({ input: child.stdout, crlfDelay: Infinity }).on('line', line => {
    receive(line).catch(error => console.error('Recorder IPC:', error));
  });
  let failure;
  child.on('error', error => { failure = error; });
  child.stdin.on('error', error => { if (!stopping) failure = error; });
  child.once('close', code => {
    const error = failure ?? new Error(`Recorder exited with code ${code}`);
    for (const call of pending.values()) call.reject(error);
    pending.clear();
    onExit(code === 0 && !failure ? null : error);
  });
  return {
    invoke,
    stop() {
      if (stopping) return;
      stopping = true;
      child.stdin.end(); // EOF asks the recorder to finalize active files before exit.
    },
  };
}

module.exports = { startRecorder };
