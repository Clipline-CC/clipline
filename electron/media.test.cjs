const test = require('node:test');
const assert = require('node:assert/strict');
const { mkdtemp, rm, writeFile } = require('node:fs/promises');
const { tmpdir } = require('node:os');
const path = require('node:path');
const { mediaResponse } = require('./media.cjs');

test('review playback serves authorized byte ranges only, including suffix seeks', async t => {
  const root = await mkdtemp(path.join(tmpdir(), 'clipline-media-'));
  t.after(() => rm(root, { recursive: true }));
  const clip = path.join(root, 'a #1.mp4');
  await writeFile(clip, '0123456789');
  const request = (range, file = clip) => mediaResponse(new Request(
    `clipline-media://localhost/file?path=${encodeURIComponent(file)}`,
    { headers: range ? { range } : {} },
  ), async (_, { path }) => {
    if (path !== clip) throw new Error('outside scope');
    return clip;
  });
  const response = await request('bytes=2-5');
  assert.equal(response.status, 206);
  assert.equal(response.headers.get('content-range'), 'bytes 2-5/10');
  assert.equal(await response.text(), '2345');
  assert.equal(await (await request('bytes=-3')).text(), '789');
  assert.equal(await (await request('bytes=6-')).text(), '6789');
  assert.equal(await (await request()).text(), '0123456789');
  assert.equal((await request('bytes=10-')).status, 416);
  assert.equal((await request('bytes=-')).status, 416);
  assert.equal((await request(null, path.join(root, 'private.mp4'))).status, 403);
});
