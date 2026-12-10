// Pure gallery grid keyboard navigation. Card geometry comes in as plain
// `{ left, top, width, height }` rectangles (the DOM layer reads them with
// getBoundingClientRect), so the row/column rules stay testable in Boa. It works
// from real geometry rather than a column count because section headers end a
// row early: a count-based Up/Down would drift off its column after a partial row.
var GalleryNavCore = (() => {
  const ROW_TOLERANCE_PX = 8;
  const KEYS = new Set(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"]);

  const isNavigationKey = (key) => KEYS.has(key);

  // Rows in top-to-bottom order; each holds its card indexes left-to-right.
  const rowsOf = (rects) => {
    const order = rects.map((_, index) => index).sort((a, b) =>
      rects[a].top - rects[b].top || rects[a].left - rects[b].left);
    const rows = [];
    for (const index of order) {
      const row = rows[rows.length - 1];
      if (row && Math.abs(rects[index].top - row.top) <= ROW_TOLERANCE_PX) {
        row.items.push(index);
      } else {
        rows.push({ top: rects[index].top, items: [index] });
      }
    }
    for (const row of rows) row.items.sort((a, b) => rects[a].left - rects[b].left);
    return rows.map((row) => row.items);
  };

  const columnCount = (rects) => (Array.isArray(rects) && rects.length ? rowsOf(rects)[0].length : 0);

  const centerX = (rect) => rect.left + rect.width / 2;

  const move = (rects, index, key, { ctrl = false } = {}) => {
    if (!Array.isArray(rects) || !rects.length) return -1;
    const last = rects.length - 1;
    const current = Math.min(last, Math.max(0, Number.isFinite(index) ? Math.trunc(index) : 0));
    if (!KEYS.has(key)) return current;
    if (key === "ArrowLeft") return Math.max(0, current - 1);
    if (key === "ArrowRight") return Math.min(last, current + 1);

    const rows = rowsOf(rects);
    const rowIndex = rows.findIndex((row) => row.includes(current));
    const row = rows[rowIndex];
    if (key === "Home") return ctrl ? 0 : row[0];
    if (key === "End") return ctrl ? last : row[row.length - 1];

    const target = rows[rowIndex + (key === "ArrowDown" ? 1 : -1)];
    if (!target) return current;
    const from = centerX(rects[current]);
    let best = target[0];
    for (const candidate of target) {
      if (Math.abs(centerX(rects[candidate]) - from) < Math.abs(centerX(rects[best]) - from)) {
        best = candidate;
      }
    }
    return best;
  };

  // Where focus should go when the card at `index` is deleted: that slot, then
  // outward alternating after/before it (index, +1, -1, +2, -2, ...). The caller
  // takes the first one still in the grid, so deleting a whole selection never
  // strands focus on the body just because both neighbours went too.
  const nearestOrder = (count, index) => {
    const total = Number.isFinite(count) ? Math.max(0, Math.trunc(count)) : 0;
    if (!total) return [];
    const from = Math.min(total - 1, Math.max(0, Number.isFinite(index) ? Math.trunc(index) : 0));
    const order = [from];
    for (let step = 1; order.length < total; step += 1) {
      if (from + step < total) order.push(from + step);
      if (from - step >= 0) order.push(from - step);
    }
    return order;
  };

  return Object.freeze({ isNavigationKey, columnCount, move, nearestOrder });
})();
