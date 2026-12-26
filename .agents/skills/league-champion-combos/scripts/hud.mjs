// Compares a Practice Tool recording with Clipline's cast detection.
// Import it from a JS eval cell: const { open } = await import("file:///<repo>/.agents/skills/league-champion-combos/scripts/hud.mjs")
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";

const LOCAL = path.join(process.env.LOCALAPPDATA ?? "", "Clipline");
const FFMPEG = path.join(LOCAL, "ffmpeg", "ffmpeg.exe");
const ffmpeg = (args) => execFileSync(FFMPEG, ["-hide_banner", "-loglevel", "error", "-y", ...args], { maxBuffer: 1 << 30 });

// Keep in step with CENTERS, activation and cooldown_blue in league_combo/hud.rs.
const FPS = 60, WIDTH = 480, HEIGHT = 108, FRAME = WIDTH * HEIGHT * 3;
const SLOTS = { Q: [-67, 35, 7], W: [-45, 35, 7], E: [-23, 35, 7], R: [-1, 35, 7], D: [21, 39, 6], F: [39, 39, 6] };

function read(rgb, start, slot, span) {
  const scaled = (n) => Math.floor((n * span + 25) / 51);
  const [cx, cy, size] = SLOTS[slot];
  const [x, y, r] = [WIDTH / 2 + scaled(cx), HEIGHT - scaled(cy), scaled(size)];
  const [tx, ty, summoner, timed] = [Math.floor(3 * r / 4), Math.floor(r / 2), "DF".includes(slot), "RDF".includes(slot)];
  let blue = 0, center = 0, dark = 0, white = 0, digits = 0, corners = 0, cornerBlue = 0;
  for (let row = y - r; row <= y + r; row++) for (let col = x - r; col <= x + r; col++) {
    const o = start + (row * WIDTH + col) * 3, [red, g, b] = [rgb[o], rgb[o + 1], rgb[o + 2]];
    const low = Math.min(red, g, b), corner = col + ty <= x && Math.abs(row - y) > ty;
    if (corner) corners++;
    if (red < 44 && g >= 32 && g <= 101 && b >= 79 && b <= 151 && b >= red + 68 && b - g >= 25 && b - g <= 69) {
      blue++;
      if (corner) cornerBlue++;
      if (Math.abs(row - y) <= ty && Math.abs(col - x) <= tx) center++;
    } else if (timed && Math.abs(row - y) <= ty && low > 120 && Math.max(red, g, b) - low < 90) digits++;
    if (red < 40 && g < 55 && b < 62) dark++;
    if (low > 120) white++;
  }
  const area = (2 * r + 1) ** 2, percent = (n) => Math.floor(100 * n / area);
  let score = percent(blue);
  if (!timed && ((score >= 45 && cornerBlue * 5 >= corners * 4) || (score >= 35 && cornerBlue * 10 >= corners * 9))) score = Math.max(score, 60);
  if (slot === "R" && digits * 25 >= area && (blue * 20 >= area * 7 || (blue * 10 >= area * 3 && cornerBlue * 20 >= corners * 11))) score = 100;
  else if (summoner) { if (blue * 5 >= area && digits * 30 >= area) score = 100; }
  else if (blue >= Math.floor(area / 2) || (slot === "R" && score >= 45)) {
    const masked = Math.floor(100 * (blue - center) / (area - (2 * tx + 1) * (2 * ty + 1)));
    score = Math.max(score, blue < Math.floor(area / 2) ? Math.min(masked, 55) : masked);
  }
  return { score, dark: percent(dark), white: percent(white) };
}

/** Average color and how many borders are gold, as in icon_color and gold_sides. */
function look(rgb, start, slot, span) {
  const scaled = (n) => Math.floor((n * span + 25) / 51);
  const [cx, cy, size] = SLOTS[slot];
  const [x, y, r] = [WIDTH / 2 + scaled(cx), HEIGHT - scaled(cy), scaled(size)];
  const at = (col, row) => { const o = start + (row * WIDTH + col) * 3; return [rgb[o], rgb[o + 1], rgb[o + 2]]; };
  const sum = [0, 0, 0], sides = [0, 0, 0, 0];
  for (let row = y - r; row <= y + r; row++) for (let col = x - r; col <= x + r; col++) at(col, row).forEach((v, i) => { sum[i] += v; });
  for (let off = -6; off <= 6; off += 2) {
    const [col, row, gold] = [x + scaled(off), y + scaled(off), [0, 0, 0, 0]];
    for (let d = scaled(8); d <= scaled(11); d++) [[col, y - d], [col, y + d], [x - d, row], [x + d, row]].forEach(([c, w], i) => {
      const [red, g, b] = at(c, w);
      if (red > 155 && g > 130 && red > b + 45 && g > b + 25) gold[i] = 1;
    });
    gold.forEach((v, i) => { sides[i] += v; });
  }
  return { color: sum.map((v) => v / (2 * r + 1) ** 2), gold: sides.filter((n) => n >= 4).length };
}

/** Clipline names a saved analysis after the clip's canonical path. See Snapshot::open_in in library/casts.rs. */
function savedAnalysis(video) {
  const id = createHash("sha256").update(`\\\\?\\${realpathSync.native(video)}`).digest("hex");
  return path.join(LOCAL, "combo-analysis", `${id}.json`);
}

/** Labels from the input log, matched to recorded presses by key and time, plus the sent keys that weren't recorded. */
function labelPresses(presses, logFile) {
  if (!logFile) return { labels: [], unrecorded: [] };
  const sent = readFileSync(logFile, "utf8").trim().split(/\r?\n/).map((l) => l.split("\t"))
    .filter((l) => l[3] === "key" && /^[QWERDF] /.test(l[4]))
    .map((l) => ({ at: l[0] / 1000, hold: (l[4].match(/hold=(\d+)/)?.[1] ?? 0) / 1000, label: l[2], key: l[4][0] }));
  // Clipline records charged abilities when the key is released.
  const match = (offset) => {
    const left = new Set(sent);
    const found = presses.map((p) => {
      const near = (s, at) => s.key === p.binding && Math.abs(at - p.t_s - offset) < 0.1;
      const hit = [...left].find((s) => near(s, s.at)) ?? [...left].find((s) => near(s, s.at + s.hold));
      left.delete(hit);
      return hit;
    });
    return { offset, found, left: [...left] };
  };
  let best = { offset: NaN, found: [], left: sent };
  for (const s of sent) for (const p of presses) if (s.key === p.binding) {
    const next = match(s.at - p.t_s);
    if (next.left.length < best.left.length) best = next;
  }
  const unrecorded = best.left.map((s) => ({ ...s, t_s: s.at - best.offset }));
  if (unrecorded.length) console.log(`${unrecorded.length} of ${sent.length} sent keys were not recorded. Was the game focused?`);
  return { labels: best.found.map((s) => s?.label), unrecorded };
}

/** `log` is the TSV written by input.ps1. */
export function open(video, { log } = {}) {
  const presses = JSON.parse(readFileSync(video.replace(/\.mp4$/i, ".markers.json"), "utf8")).league_inputs ?? [];
  const { labels, unrecorded } = labelPresses(presses, log);
  const decode = (from, seconds) => ffmpeg(["-ss", String(from), "-t", String(seconds), "-i", video, "-an", "-vf",
    // The same filter as the detector, in library/casts.rs. Other scaling shifts the scores.
    `fps=${FPS},crop=trunc(ih*4/9)*2:trunc(ih/10)*2:(iw-ow)/2:ih-oh,scale=${WIDTH}:${HEIGHT}:flags=area,format=rgb24`, "-f", "rawvideo", "-"]);

  return {
    presses, labels, unrecorded,

    /** One row per press with the casts Clipline attributed to it. Sent keys that Clipline didn't record are marked,
     *  with an estimated time to check in the video. Reads Clipline's saved analysis of this recording.
     *  Pass `casts` as the output of the print_local_combo test to see unreleased rules. */
    table({ casts } = {}) {
      const found = presses.map(() => []);
      if (casts) {
        for (const [, t, action] of casts.matchAll(/^cast\t([\d.]+)\t(.+)\t.+$/gm)) {
          // Recasts have their own action names, such as RecastQ. The last letter is the slot.
          const key = action.trim().slice(-1).toUpperCase();
          const at = presses.findLastIndex((p) => p.t_s <= +t + 0.02 && p.action.slice(-1).toUpperCase() === key);
          if (at < 0) console.log(`No press for ${action} at ${t}`); else found[at].push((+t).toFixed(2));
        }
      } else {
        const file = savedAnalysis(video);
        if (!existsSync(file)) throw new Error("Clipline hasn't analyzed this recording. Open the clip there, or pass casts from print_local_combo.");
        const { version, rules, blocks } = JSON.parse(readFileSync(file, "utf8"));
        console.log(`Saved by detector version ${version} with rules ${rules}`);
        for (const [block, { calibrated, casts: saved }] of Object.entries(blocks)) {
          if (!calibrated) console.log(`HUD not found in the 12s block at ${block * 12}s`);
          for (const c of saved) found[c.source].push((c.frame / FPS).toFixed(2));
        }
        // Clipline saves after every 12s block, so a stopped analysis has gaps. A cast up to 0.5s
        // after its press can belong to the next block, unless the key was pressed again before that.
        const analyzed = (t) => blocks[Math.floor(t / 12)] !== undefined;
        presses.forEach((p, i) => {
          const again = presses.slice(i + 1).find((q) => q.action === p.action && q.binding === p.binding)?.t_s ?? Infinity;
          if (!found[i].length && !(analyzed(p.t_s) && analyzed(Math.min(p.t_s + 0.5, again)))) found[i].push("not analyzed");
        });
      }
      const rows = presses.map((p, i) => [p.t_s, i, labels[i] ?? "", p.binding, p.t_s.toFixed(2), found[i].join(" ") || "-"]);
      // Without a single matching key there is no way to place the log on the recording.
      rows.push(...unrecorded.map((s) => [s.t_s || 0, "", s.label, s.key, s.t_s ? `~${s.t_s.toFixed(2)}` : "?", "not recorded"]));
      return rows.sort((a, b) => a[0] - b[0]).map((r) => r.slice(1).join("\t")).join("\n");
    },

    /** Presses worth checking by eye: the icon reacted but no cast was found, or a cast was found but the icon
     *  did not react. Takes the same options as `table`. Presses that look right are only counted. */
    review(options = {}, { span = 51 } = {}) {
      const rows = this.table(options).split("\n").map((l) => l.split("\t")).filter((r) => r[0] !== "" && SLOTS[r[2]]);
      const casts = rows.flatMap((r) => (/^\d/.test(r[4]) ? r[4].split(" ").map((t) => ({ slot: r[2], at: +t })) : []));
      const flagged = [];
      let fine = 0, unknown = 0;
      for (const [index, label, slot, , result] of rows) {
        if (result === "not analyzed") { unknown++; continue; }
        const press = presses[index].t_s, from = Math.max(0, Math.floor(press * FPS) / FPS - 0.2);
        const rgb = decode(from, 1.3);
        const frames = [];
        for (let f = 0; (f + 1) * FRAME <= rgb.length; f++) {
          const { score, dark, white } = read(rgb, f * FRAME, slot, span);
          frames.push({ t: from + f / FPS - press, blue: score >= 36, dark: dark >= 40, white: white >= 30, ...look(rgb, f * FRAME, slot, span) });
        }
        const base = frames.findLast((f) => f.t <= 0) ?? frames[0];
        const reaction = frames.find((f, i) => {
          if (f.t < 0.05) return false;
          const moved = (g) => g && Math.hypot(...g.color.map((v, c) => v - base.color[c])) > 28;
          return (f.blue && !base.blue) || (f.white && !base.white && !base.dark) || (f.gold >= 2 && base.gold < 2)
            || (!base.blue && !base.dark && moved(f) && moved(frames[i + 1]));
        });
        const found = /^\d/.test(result), at = found ? +result.split(" ")[0] - press : 0;
        // The icon has to react around the time of the cast. Otherwise a later press caused it. Some icons fade in, and Clipline puts a cast right before a Flash that beat its icon.
        const explained = found && reaction && reaction.t - at > -0.25 && reaction.t - at < 0.45;
        // A later tap can own the cast this press seems to have caused.
        const shared = reaction && casts.some((c) => c.slot === slot && Math.abs(c.at - press - reaction.t) < 0.1);
        if (found ? explained : !reaction || shared) { fine++; continue; }
        const why = !found ? `reacted after ${reaction.t.toFixed(2)}s, no cast`
          : reaction ? `cast at ${result}, but the icon reacted after ${reaction.t.toFixed(2)}s` : `cast at ${result} without a reaction`;
        flagged.push([index, label, slot, press.toFixed(2), why].join("\t"));
      }
      return [`${fine} of ${rows.length - unknown} presses look right`, ...(unknown ? [`${unknown} presses are in parts that weren't analyzed`] : []), ...flagged].join("\n");
    },

    /** Icon states over time, relative to `from`: `0.35:blue73 0.37:white 0.42:icon`.
     *  Blue is repeated when its score crosses 58, the level a spell needs. */
    trace(slot, from, seconds = 3, { span = 51 } = {}) {
      const rgb = decode(from, seconds);
      const out = [];
      let last;
      for (let f = 0; (f + 1) * FRAME <= rgb.length; f++) {
        const { score, dark, white } = read(rgb, f * FRAME, slot, span);
        const state = score >= 58 ? "cooldown" : score >= 20 ? "blue" : white >= 25 ? "white" : dark >= 40 ? "dark" : "icon";
        if (state !== last) out.push(`${(f / FPS).toFixed(2)}:${score >= 20 ? `blue${score}` : state}`);
        last = state;
      }
      return out.join(" ");
    },

    /** Saves stacked contact sheets of the ability bar, five frames per row. `parts` is [[from, seconds], ...]. */
    strip(out, parts, { fps = 10 } = {}) {
      const rows = parts.map(([, s]) => Math.ceil(s * fps / 5));
      const inputs = parts.flatMap(([from, s]) => ["-ss", String(from), "-t", String(s), "-i", video]);
      const sheets = parts.map((_, i) =>
        `[${i}:v]fps=${fps},scale=1280:720,crop=190:44:515:654,scale=285:66:flags=lanczos,tile=5x${rows[i]},pad=iw:ih+14:0:14:red[p${i}]`);
      const stack = parts.length > 1 ? `${parts.map((_, i) => `[p${i}]`).join("")}vstack=${parts.length}` : "[p0]null";
      ffmpeg([...inputs, "-filter_complex", [...sheets, stack].join(";"), "-frames:v", "1", "-an", out]);
      return `${out}: each row is ${5 / fps}s, a red bar starts each part`;
    },
  };
}
