const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");

test("refresh bursts share one follow-up scan after an in-flight read", async () => {
  const code = fs.readFileSync(require.resolve("../ui/app-core.js"), "utf8");
  const waits = [];
  const context = {
    captureForegroundWork: () => 1,
    isForegroundWorkCurrent: () => true,
    refreshClips: () => new Promise(resolve => waits.push(resolve)),
    refreshStorage: async () => {},
    flushDeferredPostRefreshFeedback() {},
    localClipsRequestGate: { invalidate() {} },
  };
  vm.runInNewContext(code.slice(code.indexOf("var activeLibraryRefresh"), code.indexOf("async function refreshStorage")), context);
  let completed = false;
  const first = context.refresh().then(() => { completed = true; });
  const others = [context.refresh(), context.refresh(), context.refresh()];
  assert.equal(waits.length, 1);
  waits[0]();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(completed, false);
  assert.equal(waits.length, 2);
  waits[1]();
  await first;
  assert.deepEqual(await Promise.all(others), [true, true, true]);
});
