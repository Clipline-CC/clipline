// Compares a Practice Tool recording with Clipline's cast detection.
// Import it from a JS eval cell: const { open } = await import("file:///<repo>/.agents/skills/league-champion-combos/scripts/hud.mjs")
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, statSync } from "node:fs";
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
  const [tx, ty, summoner] = [Math.floor(3 * r / 4), Math.floor(r / 2), slot === "D" || slot === "F"];
  let blue = 0, center = 0, dark = 0, white = 0, digits = 0;
  for (let row = y - r; row <= y + r; row++) for (let col = x - r; col <= x + r; col++) {
    const o = start + (row * WIDTH + col) * 3, [red, g, b] = [rgb[o], rgb[o + 1], rgb[o + 2]];
    const low = Math.min(red, g, b);
    if (red < 44 && g >= 32 && g <= 101 && b >= 79 && b <= 151 && b >= red + 68 && b - g >= 25 && b - g <= 69) {
      blue++;
      if (Math.abs(row - y) <= ty && Math.abs(col - x) <= tx) center++;
    } else if (summoner && Math.abs(row - y) <= ty && low > 120 && Math.max(red, g, b) - low < 90) digits++;
    if (red < 40 && g < 55 && b < 62) dark++;
    if (low > 120) white++;
  }
  const area = (2 * r + 1) ** 2, percent = (n) => Math.floor(100 * n / area);
  let score = percent(blue);
  if (summoner) { if (blue * 5 >= area && digits * 25 >= area) score = 100; }
  else if (blue >= Math.floor(area / 2) || (slot === "R" && score >= 45)) {
    const masked = Math.floor(100 * (blue - center) / (area - (2 * tx + 1) * (2 * ty + 1)));
    score = Math.max(score, blue < Math.floor(area / 2) ? Math.min(masked, 55) : masked);
  }
  return { score, dark: percent(dark), white: percent(white) };
}

/** Labels from the input log, matched to recorded presses by key and time. */
function labelPresses(presses, logFile) {
  if (!logFile) return [];
  const sent = readFileSync(logFile, "utf8").trim().split(/\r?\n/).map((l) => l.split("\t"))
    .filter((l) => l[3] === "key" && /^[QWERDF] /.test(l[4])).map((l) => ({ at: l[0] / 1000, label: l[2], key: l[4][0] }));
  const near = (press, offset) => sent.find((s) => s.key === press.binding && Math.abs(s.at - press.t_s - offset) < 0.1);
  let best = { hits: 0, offset: 0 };
  for (const s of sent) for (const p of presses) if (s.key === p.binding) {
    const offset = s.at - p.t_s, hits = presses.filter((q) => near(q, offset)).length;
    if (hits > best.hits) best = { hits, offset };
  }
  if (best.hits < sent.length) console.log(`Only ${best.hits} of ${sent.length} sent keys were recorded. Was the game focused?`);
  return presses.map((p) => near(p, best.offset)?.label);
}

/** `log` is the TSV written by input.ps1. */
export function open(video, { log } = {}) {
  const presses = JSON.parse(readFileSync(video.replace(/\.mp4$/i, ".markers.json"), "utf8")).league_inputs;
  const labels = labelPresses(presses, log);

  return {
    presses, labels,

    /** One row per press with the casts Clipline attributed to it. Defaults to the newest saved analysis.
     *  Pass `casts` as the output of the print_local_combo test to see unreleased rules. */
    table({ checkpoint, casts } = {}) {
      const found = presses.map(() => []);
      if (casts) {
        for (const [, t, action] of casts.matchAll(/^cast\t([\d.]+)\t(.+)\t.+$/gm)) {
          // Recasts have their own action names, such as RecastQ. The last letter is the slot.
          const key = action.trim().slice(-1).toUpperCase();
          const at = presses.findLastIndex((p) => p.t_s <= +t + 0.02 && p.action.slice(-1).toUpperCase() === key);
          if (at < 0) console.log(`No press for ${action} at ${t}`); else found[at].push((+t).toFixed(2));
        }
      } else {
        const dir = path.join(LOCAL, "combo-analysis");
        checkpoint ??= readdirSync(dir).filter((f) => f.endsWith(".json")).map((f) => path.join(dir, f))
          .sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
        const { rules, blocks } = JSON.parse(readFileSync(checkpoint, "utf8"));
        console.log(`${path.basename(checkpoint)} rules ${rules}`);
        for (const [block, { calibrated, casts: saved }] of Object.entries(blocks)) {
          if (!calibrated) console.log(`HUD not found in the 12s block at ${block * 12}s`);
          for (const c of saved) found[c.source].push((c.frame / FPS).toFixed(2));
        }
      }
      return presses.map((p, i) => [i, labels[i] ?? "", p.binding, p.t_s.toFixed(2), found[i].join(" ") || "-"].join("\t")).join("\n");
    },

    /** Icon states over time, relative to `from`: `0.35:blue73 0.37:white 0.42:icon`. */
    trace(slot, from, seconds = 3, { span = 51 } = {}) {
      const rgb = ffmpeg(["-ss", String(from), "-t", String(seconds), "-i", video, "-an", "-vf",
        `fps=${FPS},scale=960:540:flags=bilinear,crop=${WIDTH}:${HEIGHT}:240:432`, "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]);
      const out = [];
      let last;
      for (let f = 0; (f + 1) * FRAME <= rgb.length; f++) {
        const { score, dark, white } = read(rgb, f * FRAME, slot, span);
        const state = score >= 20 ? "blue" : white >= 25 ? "white" : dark >= 40 ? "dark" : "icon";
        if (state !== last) out.push(`${(f / FPS).toFixed(2)}:${state}${state === "blue" ? score : ""}`);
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
