// Pure Library card copy: the title formula, the time label that leads the
// second line, and the accessible name. DOM-free so the rules run in Boa.
//
// Only fields a card really carries feed the formula: the user's title, the
// plugin card (`plugin_summary.card`), plugin preview ticks (category + time
// only), and the League `player_summary`. Marker labels and round numbers are
// not part of the list payload, so they are never invented here.
var GalleryCardCore = (() => {
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  // The backend caps preview ticks at 64; a full strip means the list was
  // truncated, so a kill count taken from it would be wrong.
  const TICK_CAP = 64;
  const MAX_HIGHLIGHT_CLIP_S = 300;
  const SEP = " · ";

  const text = (value) => String(value == null ? "" : value).trim();

  const clock = (date) => {
    const hours = date.getHours();
    const h12 = hours % 12 === 0 ? 12 : hours % 12;
    return `${h12}:${String(date.getMinutes()).padStart(2, "0")} ${hours < 12 ? "AM" : "PM"}`;
  };

  // "Today 9:14 PM", "Yesterday 9:14 PM", "Dec 5, 8:03 AM", "Dec 31, 2025, 10:30 AM".
  const timeLabel = (unixS, nowMs = Date.now()) => {
    const seconds = Number(unixS);
    if (!Number.isFinite(seconds) || seconds <= 0) return "";
    const date = new Date(seconds * 1000);
    const now = new Date(nowMs);
    const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const startOfTomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime();
    const startOfYesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).getTime();
    const when = date.getTime();
    // Calendar dates, not "since midnight": a clip stamped after today reads as its own date.
    if (when >= startOfToday && when < startOfTomorrow) return `Today ${clock(date)}`;
    if (when >= startOfYesterday && when < startOfToday) return `Yesterday ${clock(date)}`;
    const day = `${MONTHS[date.getMonth()]} ${date.getDate()}`;
    return date.getFullYear() === now.getFullYear()
      ? `${day}, ${clock(date)}`
      : `${day}, ${date.getFullYear()}, ${clock(date)}`;
  };

  // A card titled by its date ("Dec 9 · 4:01 PM") already says the day and the
  // clock time, so line 2 keeps only the relative day ("Today"/"Yesterday") or,
  // for a clip from another year, the year the date title leaves out.
  const dayLabel = (unixS, nowMs = Date.now()) => {
    const seconds = Number(unixS);
    if (!Number.isFinite(seconds) || seconds <= 0) return "";
    const date = new Date(seconds * 1000);
    const now = new Date(nowMs);
    const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const startOfTomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime();
    const startOfYesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).getTime();
    const when = date.getTime();
    if (when >= startOfToday && when < startOfTomorrow) return "Today";
    if (when >= startOfYesterday && when < startOfToday) return "Yesterday";
    return date.getFullYear() === now.getFullYear() ? "" : String(date.getFullYear());
  };

  // What opens line 2: the full time, unless the title is the date-time itself.
  const leadLabel = (unixS, titleSource = "", nowMs = Date.now()) =>
    titleSource === "date" ? dayLabel(unixS, nowMs) : timeLabel(unixS, nowMs);

  const statValue = (value) => {
    const n = Number(value);
    return Number.isFinite(n) && n >= 0 ? Math.floor(n) : 0;
  };

  const playerKda = (summary) =>
    `${statValue(summary.kills)}/${statValue(summary.deaths)}/${statValue(summary.assists)}`;

  const csPerMin = (summary) => {
    if (!summary) return "";
    const creepScore = Number(summary.creep_score);
    const gameTimeS = Number(summary.game_time_s);
    if (!Number.isFinite(creepScore) || creepScore < 0) return "";
    if (!Number.isFinite(gameTimeS) || gameTimeS <= 0) return "";
    return `${(creepScore / (gameTimeS / 60)).toFixed(1)} CS/min`;
  };

  // "3K" when a short, untruncated clip holds two or more kill ticks.
  const killHighlight = (pluginSummary, kind, durationS) => {
    const ticks = pluginSummary && Array.isArray(pluginSummary.ticks) ? pluginSummary.ticks : [];
    if (!ticks.length || ticks.length >= TICK_CAP) return "";
    if (kind === "session") return "";
    if (Number.isFinite(Number(durationS)) && Number(durationS) > MAX_HIGHLIGHT_CLIP_S) return "";
    const kills = ticks.filter((tick) => tick && tick.category === "kill").length;
    return kills >= 2 ? `${kills}K` : "";
  };

  const cardTitle = ({
    customTitle = "",
    nameStem = "",
    previewTitle = "",
    titleSource = "clip",
    fallbackTitle = "",
    kind = "",
    durationS = NaN,
    playerSummary = null,
    pluginSummary = null,
  } = {}) => {
    const custom = text(customTitle);
    if (custom) return { title: custom, source: "custom" };

    const preview = text(previewTitle);
    const summaryTitled = titleSource === "summary" && preview;
    if (summaryTitled) {
      const champion = playerSummary && text(playerSummary.champion_name);
      if (champion) return { title: `${champion}${SEP}${playerKda(playerSummary)}`, source: "champion" };
      const highlight = killHighlight(pluginSummary, kind, durationS);
      if (highlight) return { title: `${highlight}${SEP}${preview}`, source: "highlight" };
      return { title: preview, source: pluginSummary ? "plugin" : "preview" };
    }

    // No custom or plugin title: an untouched filename is not a title, so read the date.
    const stem = text(nameStem);
    const fallback = text(fallbackTitle);
    // A preview that already is the date fallback (a trim's resolved title) is a
    // date title, so line 2 does not repeat the time it says.
    if (preview && preview !== stem && preview !== fallback) return { title: preview, source: "preview" };
    return { title: fallback || preview || stem, source: "date" };
  };

  const WORD_CHAR = /[\p{L}\p{N}]/u;

  // True when `needle` appears in `haystack` as whole words, so a one-letter
  // facet like "T" is not "found" inside "Dust II" or "Train".
  const containsWhole = (haystack, needle) => {
    let from = 0;
    for (;;) {
      const at = haystack.indexOf(needle, from);
      if (at < 0) return false;
      const before = at === 0 ? "" : haystack[at - 1];
      const after = haystack[at + needle.length] || "";
      if (!WORD_CHAR.test(before) && !WORD_CHAR.test(after)) return true;
      from = at + 1;
    }
  };

  // Line 2 always opens with the time so truncation eats the tail, not the date.
  const metaLine = ({ time = "", title = "", parts = [] } = {}) => {
    const haystack = text(title).toLowerCase();
    const seen = new Set();
    const out = [];
    for (const raw of [time, ...parts]) {
      const part = text(raw);
      if (!part) continue;
      const key = part.toLowerCase();
      if (seen.has(key) || (haystack && containsWhole(haystack, key) && part !== text(time))) continue;
      seen.add(key);
      out.push(part);
    }
    return out.join(SEP);
  };

  const ariaLabel = ({ title = "", kindLabel = "", duration = "", time = "", favorite = false } = {}) =>
    [title, kindLabel, duration, time, favorite ? "favorite" : ""].map(text).filter(Boolean).join(", ");

  return Object.freeze({ timeLabel, dayLabel, leadLabel, cardTitle, csPerMin, metaLine, ariaLabel });
})();
