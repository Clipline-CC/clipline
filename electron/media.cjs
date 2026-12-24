const { open } = require('node:fs/promises');
const { extname } = require('node:path');
const { Readable } = require('node:stream');

const mime = {
  '.mp4': 'video/mp4', '.m4a': 'audio/mp4', '.wav': 'audio/wav', '.ogg': 'audio/ogg',
  '.png': 'image/png', '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg', '.webp': 'image/webp',
};

// Chromium seeks by reopening a single byte range. Keep even full-session
// recordings out of the IPC pipe and close the handle when a seek is aborted.
async function mediaResponse(request, invoke) {
  const url = new URL(request.url);
  if (url.host !== 'localhost' || url.pathname !== '/file' || !['GET', 'HEAD'].includes(request.method)) {
    return new Response(null, { status: 400 });
  }
  const path = await invoke('media_path', { path: url.searchParams.get('path') }).catch(() => null);
  const type = path && mime[extname(path).toLowerCase()];
  if (!type) return new Response(null, { status: 403 });
  const file = await open(path, 'r').catch(() => null);
  if (!file) return new Response(null, { status: 404 });
  let streaming = false;
  try {
    const { size } = await file.stat();
    const headers = { 'Content-Type': type, 'Accept-Ranges': 'bytes', 'Access-Control-Allow-Origin': 'clipline://app' };
    // Range only modifies GET; a HEAD probe describes the entire recording.
    const range = request.method === 'GET' && request.headers.get('range');
    let start = 0, end = size - 1;
    if (range) {
      const parts = /^bytes=(\d*)-(\d*)$/i.exec(range);
      if (parts) {
        start = parts[1] ? Number(parts[1]) : Math.max(0, size - Number(parts[2]));
        if (parts[1] && parts[2]) end = Math.min(end, Number(parts[2]));
      }
      if (!parts || start > end) {
        return new Response(null, { status: 416, headers: { 'Content-Range': `bytes */${size}` } });
      }
      headers['Content-Range'] = `bytes ${start}-${end}/${size}`;
    }
    headers['Content-Length'] = String(end - start + 1);
    const options = { status: range ? 206 : 200, headers };
    if (!size || request.method === 'HEAD') return new Response(null, options);
    // Every chunk crosses several stream layers in the browser process; Node's
    // 64 KiB default makes seeking in high-bitrate recordings expensive.
    const stream = file.createReadStream({ start, end, signal: request.signal, highWaterMark: 512 * 1024 });
    streaming = true;
    return new Response(Readable.toWeb(stream), options);
  } finally {
    if (!streaming) await file.close();
  }
}

module.exports = { mediaResponse };
