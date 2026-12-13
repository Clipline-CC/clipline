// Run with node scripts/league-ability-editor.cjs. The generated HTML works offline.
const fs = require("node:fs");
const path = require("node:path");
const root = path.join(__dirname, "..");
const csv = fs.readFileSync(path.join(root, "apps/clipline-app/league-abilities.csv"), "utf8").trim();
const out = path.join(root, "target/league-ability-editor.html");

function editor(source) {
  const $ = id => document.getElementById(id);
  const [header, ...lines] = source.split(/\r?\n/);
  const original = lines.map(s => s.split(","));
  const types = {
    "": ["Unreviewed", "Uses Standard until you choose a rule."],
    Standard: ["Standard", "A blue cooldown starts on each cast, including repeated casts like Riven Q."],
    Duration: ["Duration", "The gold border appears when the effect starts. Ignore expiry, like Braum E."],
    Recast: ["Recast · 5s", "Gold border, then a second press and cooldown before the five-second window ends."],
    Recast3: ["Recast · 3s", "Same gold border sequence with a three-second window."],
    Empowered: ["Empowered", "The icon turns dim gray while the next attack is armed. Needs a visible mana bar."],
    Delayed: ["Delayed", "The icon dims and cooldown follows within 1.5 seconds. Count the initial change."],
    Transformation: ["Transformation", "At least two ability icons swap colors together. Uses the original spell artwork."],
  };
  const presets = {
    Mega: "Mega form", LeeRecast: "Energy recast", GreenRecast: "Green recast", BuffDelay: "Buff delay",
    HealDelay: "Heal delay", FadeDelay: "Fade delay", Aim: "Aimed cast", Pulse: "Reposition", Purple: "Purple icon",
  };
  const key = "clipline.abilityDraft.v1";
  let rows = original.map(row => row.slice());
  const valid = (v, baseline) => Object.hasOwn(types, v) || (v === baseline && Object.hasOwn(presets, v));
  const normalize = s => s.toLowerCase().replace(/[^a-z0-9]/g, "");
  const progress = () => {
    const total = rows.length * 4, done = total - rows.reduce((n,r) => n + r.slice(1).filter(v => !v).length, 0);
    $("summary").textContent = done + " / " + total + " assigned";
    $("bar").max = total;
    $("bar").value = done;
  };
  const save = () => {
    progress();
    try {
      localStorage.setItem(key, JSON.stringify({source, rows}));
      $("status").textContent = "Draft saved in this browser";
    } catch { $("status").textContent = "Browser storage unavailable. Export to keep your work."; }
  };
  function validate(data) {
    if (!Array.isArray(data) || data.length !== original.length) throw Error("Wrong roster length");
    for (const [i, row] of data.entries()) {
      if (!Array.isArray(row) || row.length !== 5 || row[0] !== original[i][0] ||
          row.some((v,j) => j && (typeof v !== "string" || !valid(v, original[i][j])))) {
        throw Error("Check row " + (i+2) + " for " + original[i][0]);
      }
    }
    return data;
  }
  try {
    const draft = JSON.parse(localStorage.getItem(key));
    if (draft && draft.source === source) {
      rows = validate(draft.rows);
      $("status").textContent = "Restored your browser draft";
    }
  } catch { $("status").textContent = "Export a CSV to keep your work."; }
  function filter() {
    let visible = 0;
    const query = normalize($("find").value);
    const mode = $("filter").value;
    for (const [i, el] of Array.from($("body").rows).entries()) {
      const row = rows[i];
      el.hidden = !normalize(row[0]).includes(query) ||
        (mode === "todo" && !row.includes("")) ||
        (mode === "changed" && !row.some((v,j) => original[i][j] !== v)) ||
        (mode === "special" && !row.slice(1).some(v => v && v !== "Standard"));
      if (!el.hidden) visible++;
    }
    $("count").textContent = visible + " champions";
    $("empty").hidden = visible !== 0;
  }
  function render() {
    $("body").replaceChildren();
    rows.forEach((row, i) => {
      const tr = $("body").insertRow();
      tr.insertCell().textContent = row[0];
      const selects = [];
      const fill = document.createElement("button");
      fill.textContent = "Fill standard";
      fill.title = "Set only the unreviewed slots to Standard";
      fill.setAttribute("aria-label", row[0] + " fill unreviewed slots with Standard");
      const refresh = () => {
        selects.forEach((s,k) => {
          const v = row[k+1];
          s.value = v;
          s.className = !v ? "blank" : v === "Standard" ? "standard" : "custom";
          s.title = types[v]?.[1] || "Existing tuned rule for this slot";
        });
        fill.disabled = !row.includes("");
      };
      for (let j = 1; j <= 4; j++) {
        const s = document.createElement("select");
        s.setAttribute("aria-label", row[0] + " " + "QWER"[j-1]);
        for (const [code,[label]] of Object.entries(types)) s.add(new Option(label, code));
        const preset = original[i][j];
        if (Object.hasOwn(presets, preset)) s.add(new Option(presets[preset], preset));
        s.onchange = () => { row[j] = s.value; refresh(); save(); filter(); };
        tr.insertCell().append(s);
        selects.push(s);
      }
      fill.onclick = () => {
        for (let j = 1; j <= 4; j++) row[j] ||= "Standard";
        refresh(); save(); filter();
      };
      tr.insertCell().append(fill);
      refresh();
    });
    progress(); filter();
  }
  $("find").oninput = $("filter").onchange = filter;
  $("export").onclick = () => {
    const text = [header, ...rows.map(row => row.join(",")), ""].join("\n");
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([text], {type:"text/csv;charset=utf-8"}));
    link.download = "league-abilities.csv";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  };
  $("load").onclick = () => $("csv").click();
  $("csv").onchange = async e => {
    const file = e.target.files[0];
    if (!file) return;
    e.target.value = "";
    try {
      if (file.size > 100000) throw Error("File too large");
      const [head, ...data] = (await file.text()).trim().split(/\r?\n/);
      if (head !== header) throw Error("Expected " + header);
      const next = validate(data.map(s => s.split(",")));
      if (!confirm("Replace this browser draft with the imported CSV?")) return;
      rows = next;
      save(); render();
    } catch (err) { $("status").textContent = "Import failed. " + err.message; }
  };
  for (const [label, hint] of Object.values(types).slice(1)) {
    const item = document.createElement("p");
    const title = document.createElement("strong");
    title.textContent = label;
    item.append(title, " " + hint);
    $("guide").append(item);
  }
  render();
}

fs.mkdirSync(path.dirname(out), {recursive: true});
fs.writeFileSync(out, `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Clipline · Ability roster</title>
<style>
*{box-sizing:border-box}body{margin:0;background:#0d1118;color:#e9eef6;font:15px/1.5 system-ui,sans-serif;color-scheme:dark}
main{width:min(1240px,96%);margin:auto;padding:32px 8px}header,nav,.actions{display:flex;align-items:center;gap:12px;flex-wrap:wrap}
header{justify-content:space-between}h1{font-size:30px;letter-spacing:-.9px;margin:4px 0}
small,th{font-weight:700;font-size:12px;letter-spacing:1.3px;text-transform:uppercase;color:#94d6ff}
p{color:#aebdce;margin:4px 0}strong{color:#e9eef6}#status{font-size:13px;margin-top:6px}
button,input,select{font:inherit;padding:9px 12px;border:1px solid #354255;background:#18202c;border-radius:7px;color:inherit}
button,select,summary{cursor:pointer}button{font-weight:600}button:hover,select:hover{border-color:#8abfe6}
button:disabled{opacity:.35;cursor:default}#export{background:#88dafd;border-color:transparent;color:#092233}
:focus-visible{outline:2px solid #8ee5fa;outline-offset:2px}nav{margin:18px 0 12px}nav input{flex:1;min-width:160px}
#count{font-size:14px;color:#aebdce}progress{height:9px;width:180px;accent-color:#7ae2c5}
details{margin-top:16px;padding:12px 16px;border:1px solid #283749;border-radius:9px;background:#131b26}
summary{font-weight:600;color:#9edafa}#guide{display:grid;grid-template-columns:repeat(auto-fit,minmax(290px,1fr));gap:8px;padding-top:12px}
#guide strong{display:block}section{overflow:auto;max-height:65vh;border:1px solid #2a3546;border-radius:10px}
table{width:100%;min-width:935px;border-collapse:separate;border-spacing:0;text-align:left}
th{position:sticky;top:0;z-index:1;background:#202e3f;padding:13px 16px}td{background:#141b26;border-top:1px solid #222f3d;padding:8px}
td:first-child{padding-left:16px;font-weight:600;min-width:155px}tr:hover td{background:#1b2533}
td select{width:100%;font-size:14px;padding:8px}td button{font-size:13px;white-space:nowrap}
.blank{color:#98a7bb;background:#101721}.standard{color:#c5ddfa}.custom{color:#98eed7;border-color:#357567;background:#143337}
#empty{text-align:center;padding:24px}footer{font-size:13px;margin-top:12px;color:#94a6bc}
</style>
<main>
<header><div><small>Clipline &nbsp; / &nbsp; League of Legends</small><h1>Ability roster</h1></div>
<div><div class="actions"><button id="load">Import CSV</button><input id="csv" type="file" accept=".csv" hidden>
<button id="export">Export CSV ↓</button></div><p role="status" id="status">Offline · No changes yet</p></div></header>
<p>Choose what happens on the HUD when each spell fires. Unreviewed slots use Standard.</p>
<details><summary>Which rule fits?</summary><div id="guide"></div>
<p>Keep prefilled special variants unless you have evidence for another rule. Recasts require a second input before expiry.
If nothing fits, leave the slot unreviewed and note a clip time for follow-up.</p></details>
<nav><input type="search" id="find" placeholder="Find a champion" aria-label="Find a champion">
<select id="filter" aria-label="Show champions"><option value="all">All champions</option><option value="todo">Needs review</option>
<option value="changed">My changes</option><option value="special">Special rules</option></select>
<span id="count"></span><progress id="bar" aria-label="Assignment progress"></progress><strong id="summary"></strong></nav>
<section><table><thead><tr><th>Champion</th><th>Q</th><th>W</th><th>E</th><th>R</th><th>Unreviewed</th></tr></thead>
<tbody id="body"></tbody></table><p id="empty" hidden>No matches. Try another name or filter.</p></section>
<footer>Fill standard only affects blank slots on that row. Export the full roster anytime to share or back up your draft.
The CSV takes effect when included in a new Clipline build.</footer>
</main>
<script>(${editor.toString()})(${JSON.stringify(csv).replaceAll("<","\\u003c")});</script>
</html>`);
console.log(out);
