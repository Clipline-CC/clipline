// Pure Library date sections for "Arrange by: Recent dates". DOM-free so the
// calendar rules run in Boa. Buckets are Today, Yesterday, This week, Last
// week (calendar weeks, Monday start), then one bucket per month for the last
// twelve months and one per year beyond that, always newest bucket first.
var GalleryDateCore = (() => {
  const MONTH_NAMES = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
  ];
  const MONTH_BUCKET_SPAN = 12;
  // Finite, tiered ranks so every bucket sorts strictly: the relative buckets
  // sit above any month/year rank (year * 12 + month), "Earlier" below all.
  const RELATIVE_RANK_BASE = 1e9;
  const EARLIER_RANK = -1;

  const startOfDay = (y, m, d) => new Date(y, m, d).getTime();

  const bucketFor = (unixS, now) => {
    const seconds = Number(unixS);
    // Missing, zero, negative, or non-numeric timestamps are "no date", not 1970.
    if (!(seconds > 0) || !Number.isFinite(seconds)) return { key: "earlier", label: "Earlier", rank: EARLIER_RANK };
    const ms = seconds * 1000;
    const y = now.getFullYear();
    const m = now.getMonth();
    const d = now.getDate();
    const today = startOfDay(y, m, d);
    const yesterday = startOfDay(y, m, d - 1);
    // Monday-based week: getDay() is 0 for Sunday, so Sunday sits 6 days after Monday.
    const sinceMonday = (now.getDay() + 6) % 7;
    const thisWeek = startOfDay(y, m, d - sinceMonday);
    const lastWeek = startOfDay(y, m, d - sinceMonday - 7);
    if (ms >= today) return { key: "today", label: "Today", rank: RELATIVE_RANK_BASE };
    if (ms >= yesterday) return { key: "yesterday", label: "Yesterday", rank: RELATIVE_RANK_BASE - 1 };
    if (ms >= thisWeek) return { key: "this-week", label: "This week", rank: RELATIVE_RANK_BASE - 2 };
    if (ms >= lastWeek) return { key: "last-week", label: "Last week", rank: RELATIVE_RANK_BASE - 3 };
    const date = new Date(ms);
    const monthsAgo = (y - date.getFullYear()) * 12 + (m - date.getMonth());
    if (monthsAgo < MONTH_BUCKET_SPAN) {
      return {
        key: `month-${date.getFullYear()}-${date.getMonth()}`,
        label: `${MONTH_NAMES[date.getMonth()]} ${date.getFullYear()}`,
        rank: date.getFullYear() * 12 + date.getMonth() + 0.5,
      };
    }
    return { key: `year-${date.getFullYear()}`, label: String(date.getFullYear()), rank: date.getFullYear() * 12 };
  };

  // `items` keep their incoming order inside each bucket; only buckets are ordered.
  const buckets = (items, nowMs = Date.now()) => {
    const now = new Date(nowMs);
    const byKey = new Map();
    for (const item of items || []) {
      const bucket = bucketFor(item && item.modified_unix, now);
      if (!byKey.has(bucket.key)) byKey.set(bucket.key, { label: bucket.label, rank: bucket.rank, clips: [] });
      byKey.get(bucket.key).clips.push(item);
    }
    return [...byKey.values()]
      .sort((a, b) => b.rank - a.rank)
      .map(({ label, clips }) => ({ label, clips }));
  };

  return Object.freeze({ buckets });
})();
