// Run with node scripts/league-ability-editor.cjs. The generated HTML works offline.
const fs = require("node:fs");
const path = require("node:path");
const root = path.join(__dirname, "..");
const csv = fs.readFileSync(path.join(root, "apps/clipline-app/league-abilities.csv"), "utf8");
const review = process.argv.includes("--review") ? require("./classify-league-abilities.cjs").review(csv) : null;
const out = path.join(root, review ? "target/league-ability-review.html" : "target/league-ability-editor.html");

function editor(source, cards) {
  const $ = id => document.getElementById(id);
  const [header, ...lines] = source.split(/\r?\n/);
  const original = lines.map(s => s.split(","));
  const types = {
    "": ["Unreviewed", "Uses Standard until you choose a rule."],
    Standard: ["Standard", "A blue cooldown starts on each cast, including repeated casts like Riven Q."],
    Buffered: ["Buffered", "Allow up to 0.85 seconds from the press to a fresh cooldown, like Tahm Kench Q after W."],
    Queued: ["Queued", "Allow up to 1.25 seconds, and keep a direct cast ahead of a later Flash, like Akali Q."],
    Targeted: ["Targeted", "Like Default, but the champion can walk for up to 2 seconds to reach a target that's out of range, like Annie Q."],
    Windup: ["Windup", "Allow up to 2 seconds for a fresh cooldown. Count the cast when the spell fires. For spells that need a target or can walk into range first, like Garen R."],
    UntargetedWindup: ["Untargeted windup", "Like Windup, for spells that need no target. They rarely fail once they are ready, so pressing again while one winds up changes nothing. Ezreal R and Sejuani W."],
    Duration: ["Duration", "The gold border appears when the effect starts. Ignore expiry, like Braum E."],
    SlowDuration: ["Slow duration", "Like Duration, but the gold border comes up to 1.25 seconds after the press. Senna E."],
    DarkActivation: ["Dark activation", "The icon goes dark with a gold border on every cast. Cooldown may start much later, like Ahri W and R."],
    Rearm: ["Locked second cast", "The icon turns gray for a moment and flashes white before a second cast. The cooldown starts with that second cast or when the spell ends, like Anivia Q."],
    SlowRearm: ["Slow locked second cast", "Like Locked second cast, but the first change comes up to 0.75 seconds after the press. Draven R."],
    Finale: ["Ends late", "Nothing shows the cast. The cooldown starts 3.5 seconds after the press, when the spell ends. Yuumi R."],
    Channel: ["Channel", "The icon stays dim by itself while the spell is active, like Aurelion Sol Q and E. A cooldown at the end is not another cast."],
    Burial: ["Burial", "Like Channel, and it also counts when the blue icon turns green at once. Yorick Q."],
    Spent: ["Spent", "The icon goes dark and stays dark until the spell can be used again, with no cooldown. Shyvana R."],
    Charges: ["Charges", "Using a charge only changes the number in the icon corner, like Bard W. The last charge starts a normal cooldown."],
    Drop: ["Fading lock", "The icon turns gray or blue at once and recovers by itself, with no cooldown. Karthus Q and E."],
    Descent: ["Pale until it cools down", "The icon turns pale at once and gets its cooldown when the spell ends, which is not another cast. Master Yi Q and Samira R."],
    Tint: ["Changed color", "The icon changes color by itself while the spell is active. A cooldown at the end is not another cast. Kayn E."],
    Possess: ["Hide inside", "The icon goes gray, then shows other art while he hides in the target. Leaving early is a second cast, and leaving by himself is not. Kayn R."],
    Ferocity: ["Ferocity", "Q, W and E turn gold together with four stacks and back with the next spell, which shows no cooldown. Use it on W and E. Rengar."],
    Reset: ["Reset", "Other spells reset this one with a bright burst. A cast right after it stays hidden until the burst fades. Ryze Q."],
    Pull: ["Quick pull", "Like Default, but the second cast can come during the short white flash that shows the first one hit. Swain E, Thresh Q."],
    Veil: ["Shining cooldown", "A shine weakens the blue of the cooldown, so watch for the green icon turning blue. Also for a lock that fades at once. Teemo W, Urgot W, Yone E."],
    Hue: ["Color swap", "The first cast turns the green icon red. The cooldown starts with the second cast or when the spell ends. Warwick E."],
    Blink: ["White flash", "The first cast only flashes the icon white. The cooldown starts with the second cast or when the spell ends. Lux E, Quinn R, Viktor R and Vel'Koz Q."],
    Mist: ["Mist", "A gold border with a short lock, then a second cast that dims the icon until the effect ends. Gwen W."],
    Burst: ["Burst", "A bright yellow burst covers the icon on every cast, including repeated ones, like Gwen R."],
    Toggle: ["Toggle", "The icon dims for a moment each time the spell is switched on or off, like Heimerdinger R. The full cooldown is not a cast."],
    Palette: ["Palette", "The first key opens a list of three spells and the second casts one. Both count when the first key starts to cool down, like Hwei Q then E."],
    Storm: ["Storm", "A gold border after the first cast, then a cooldown with the second cast or when the spell ends by itself. Janna Q."],
    Cards: ["Cards", "Like Storm, and the second cast mutes the icon until an attack starts the cooldown. Twisted Fate W, Varus W, Zac Q."],
    Rappel: ["Rappel", "The other icons and both summoner spells dim while she hangs in the air. The cooldown only starts when she lands. Elise E. Also Sion R and Taliyah R."],
    Recast: ["Recast · 5s", "Gold border, then a second press and cooldown before the five-second window ends."],
    Recast3: ["Recast · 3s", "Same gold border sequence with a three-second window."],
    GlacialPath: ["Muted timer recast", "A countdown over muted blue artwork opens the second cast, like Lissandra E."],
    GreenRecast: ["Green recast", "A green icon opens a five-second window for the second cast, like Rakan E."],
    Empowered: ["Empowered", "The icon turns dim gray while the next attack is armed. Needs a visible mana bar."],
    Delayed: ["Delayed", "The icon dims and cooldown follows within 1.5 seconds. Count the initial change."],
    ShieldDelay: ["Shield delay", "The icon goes dark when the shield activates. Confirm with a cooldown within 3 seconds, like Tahm Kench E."],
    Transformation: ["Transformation", "At least two ability icons swap colors together. Uses the original spell artwork."],
    Release3: ["Release · 3s", "Record key-up before 3 seconds. Require a fresh blue cooldown, as for Pyke Q."],
    Release4: ["Release · 4s", "Use a 4-second limit for Varus Q, Pantheon Q and Poppy R. Ignore repeated flashes."],
    Release4250ms: ["Release · 4.25s", "Allow a small timing margin for late Vi Q releases. This limit is experimental."],
    Release4500ms: ["Release · 4.5s", "Use a 4.5-second limit for Zac E. A gold border is optional."],
    AutoCharge2: ["Auto charge · 2s", "Follow the lock on the other spells until it ends, including automatic release after two seconds, like Galio W."],
  };
  const presets = {
    Form: "Form change", Curtain: "Ultimate that hides the bar (Jhin, Xerath)", Mega: "Mega form", LeeRecast: "Energy recast", DarkinBlade: "Three-stage Q", MarkDash: "Marked dash", Boomerang: "Returning throw", Camouflage: "Camouflage", Swing: "Hook and swing", Burrow: "Burrow", WeaponShot: "Weapon Q", WeaponSwap: "Weapon swap", BuffDelay: "Buff delay",
    Attach: "Attached to an ally", Chain: "Kill resets", Devour: "Long windup", HealDelay: "Heal delay", FadeDelay: "Fade delay", Aim: "Aimed cast", Purple: "Purple icon",
  };
  const key = cards ? "clipline.abilityReview.v1" : "clipline.abilityDraft.v1";
  const card = (i,j) => cards?.[i*4+j-1];
  const initial = original.map((row,i) => row.map((v,j) =>
    v || (card(i,j)?.confidence === "High" ? card(i,j).suggestion : "")));
  let rows = initial.map(row => row.slice());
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
  if (cards) {
    validate(initial);
    const prefilled = cards.filter(c => !c.assigned && c.confidence === "High").length;
    $("status").textContent = cards.filter(c=>c.assigned).length + " existing · " + prefilled + " high-confidence prefills";
    $("family").hidden = false;
    for (const name of [...new Set(cards.map(c=>c.family))].sort()) {
      $("family").add(new Option(name + " (" + cards.filter(c=>c.family===name).length + ")",name));
    }
    for (const confidence of ["High","Medium","Low"]) {
      $("filter").add(new Option(confidence + " confidence",confidence));
    }
    $("filter").add(new Option("Existing rules","assigned"));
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
    const family = $("family").value;
    for (const [i, el] of Array.from($("body").rows).entries()) {
      const row = rows[i];
      const matches = row.slice(1).map((v,k) => {
        const c = card(i,k+1);
        if (family && c.family !== family) return false;
        if (mode === "todo") return !v;
        if (mode === "changed") return initial[i][k+1] !== v;
        if (mode === "special") return v && v !== "Standard";
        if (mode === "assigned") return c.assigned;
        return mode === "all" || c.confidence === mode;
      });
      el.hidden = !normalize(row[0]).includes(query) || !matches.some(Boolean);
      if (cards) matches.forEach((match,k)=>el.cells[k+1].classList.toggle("match", !!match && !!family));
      if (!el.hidden) visible++;
    }
    $("count").textContent = visible + " champions";
    $("empty").hidden = visible !== 0;
  }
  function evidence(c, select) {
    const b = document.createElement("button");
    b.className = "evidence " + (c.assigned ? "existing" : c.confidence);
    b.textContent = c.family + " · " + (c.assigned ? "Existing" : c.confidence);
    b.title = c.reason;
    b.setAttribute("aria-label", c.champion + " " + c.slot + " evidence, " + b.textContent);
    b.onclick = () => {
      $("spell").textContent = c.champion + " " + c.slot + " · " + c.family;
      $("why").textContent = c.reason;
      $("fit").textContent = c.confidence + " confidence · " +
        (c.suggestion ? "Suggested rule " + types[c.suggestion][0] : "Needs footage before choosing a rule");
      $("preserve").textContent = c.assigned ? "Keep the existing " + (presets[c.assigned] || types[c.assigned][0]) + " rule unless new footage supports a change." : "";
      $("sources").replaceChildren();
      for (const src of c.sources) {
        const link = document.createElement("a");
        link.href = src.link;
        link.target = "_blank";
        link.rel = "noreferrer";
        link.textContent = src.name + " ↗";
        link.title = "Wiki template revision " + src.revision;
        const item = document.createElement("p");
        const timing = src.notes.length ? src.notes.join(" / ") : "Start unspecified";
        item.append(link, " · Cooldown · " + timing);
        $("sources").append(item);
      }
      $("apply").hidden = !!(select.value || c.assigned || !c.suggestion);
      $("apply").onclick = () => {
        $("info").close();
        select.value = c.suggestion;
        select.onchange();
      };
      $("info").showModal();
    };
    return b;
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
        const cell = tr.insertCell();
        cell.append(s);
        if (cards) cell.append(evidence(card(i,j),s));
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
  $("find").oninput = $("filter").onchange = $("family").onchange = filter;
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
      // Viktor R was Pulse and Vel'Koz Q was TimerRecast before they became Blink.
      const next = validate(data.map(s => s.replace(/^(Viktor,.*),Pulse$/, "$1,Blink")
        .replace(/^(Vel'Koz),TimerRecast,/, "$1,Blink,").split(",")));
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
<title>Clipline · ${review ? "Ability review" : "Ability roster"}</title>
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
.evidence{display:block;padding:4px 1px 0;background:none;border:0;font-size:12px;color:#accafa}
.evidence:hover{text-decoration:underline}.existing,.High{color:#85dfc9}.Low{color:#f2c27d}
td.match{box-shadow:inset 0 -2px #83d7f7;background:#203347}
dialog{color:inherit;background:#141f2e;border:1px solid #435c75;border-radius:14px;width:min(480px,95vw);padding:24px}
dialog::backdrop{background:#050b13bc}dialog h2{margin:4px 0 12px}dialog p{color:#c4cedc}
#sources{border-top:1px solid #354255;margin:18px 0;padding-top:10px}a,#fit{color:#93d9ff}#preserve{color:#85dfc9}
</style>
<main>
<header><div><small>Clipline &nbsp; / &nbsp; League of Legends</small><h1>${review ? "Ability review" : "Ability roster"}</h1></div>
<div><div class="actions"><button id="load">Import CSV</button><input id="csv" type="file" accept=".csv" hidden>
<button id="export">Export CSV ↓</button></div><p role="status" id="status">Offline · No changes yet</p></div></header>
<p>${review ? "Click a mechanic below a slot for wiki evidence and what to check in a clip. Confidence estimates the rule fit. Only the dropdown exports." : "Choose what happens on the HUD when each spell fires."} Unreviewed slots use Standard.</p>
<dialog id="info" aria-labelledby="spell"><small>Ability evidence</small><h2 id="spell"></h2><p id="fit"></p>
<p id="why"></p><p id="preserve"></p><div id="sources"></div>
<form method="dialog" class="actions"><button>Close</button><button type="button" id="apply">Apply suggestion</button></form></dialog>
<details><summary>Which rule fits?</summary><div id="guide"></div>
<p>Keep prefilled special variants unless you have evidence for another rule. Recasts require a second input before expiry.
If nothing fits, leave the slot unreviewed and note a clip time for follow-up.</p></details>
<nav><input type="search" id="find" placeholder="Find a champion" aria-label="Find a champion">
<select id="filter" aria-label="Show champions"><option value="all">All champions</option><option value="todo">Needs review</option>
<option value="changed">My changes</option><option value="special">Special rules</option></select>
<select id="family" aria-label="Mechanic" hidden><option value="">All mechanics</option></select>
<span id="count"></span><progress id="bar" aria-label="Assignment progress"></progress><strong id="summary"></strong></nav>
<section><table><thead><tr><th>Champion</th><th>Q</th><th>W</th><th>E</th><th>R</th><th>Unreviewed</th></tr></thead>
<tbody id="body"></tbody></table><p id="empty" hidden>No matches. Try another name or filter.</p></section>
<footer>Fill standard only affects blank slots on that row. Export the full roster anytime to share or back up your draft.
The CSV takes effect when included in a new Clipline build.</footer>
</main>
<script>(${editor.toString()})(...${JSON.stringify([csv.trim(),review]).replaceAll("<","\\u003c")});</script>
</html>`);
console.log(out);
