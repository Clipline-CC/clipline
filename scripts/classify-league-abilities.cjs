// Offline only. Use the cached wiki snapshot with league-ability-editor.cjs --review.
const fs = require("node:fs");
const path = require("node:path");
const snapshot = path.resolve(__dirname, "../target/league-wiki/league-ability-data.json");

function chargeReason(text) {
  const seconds = text.match(/\bup to ([\d.]+) seconds?\b/i)?.[1];
  const ramp = text.match(/over the first ([\d.]+) seconds? of the channel/i)?.[1];
  const hold = (seconds ? "Hold up to " + seconds + "s. " : "") +
    (ramp ? "Scaling over the first " + ramp + "s. " : "");
  const interrupted = text.match(/if the charge is interrupted, .{1,100}?a ([\d.]+)-second cooldown/i)?.[1];
  const penalty = interrupted ? " Interruption triggers a " + interrupted + "s cooldown." : "";
  if (/completes without reactivation/i.test(text)) {
    const full = /full cooldown/i.test(text) ? " A full cooldown can still follow." : "";
    return hold + "Timeout cancels the cast." + full + penalty + " Check for an actual release.";
  }
  if (/does so automatically afterwards/i.test(text)) {
    const interrupt = /afterwards or if it is interrupted/i.test(text) ? " or interruption" : "";
    return hold + "Automatic release on timeout" + interrupt + "." + penalty + " Count the effect once.";
  }
  return hold + "Check tap, hold, release and cancellation separately.";
}

// A family describes play, while a suggestion must be an actual generic HUD rule.
// Confidence concerns the rule fit. Never infer icon color from a cooldown tooltip.
function predict(row) {
  const variants = row.wiki.variants;
  const first = variants[0];
  const text = first.raw.rows.map(x => x.text).join(" ").replace(/\s+/g," ");
  const active = text.slice(Math.max(0, text.indexOf("Active:")));
  const start = first.fields.cooldown?.cdstart;
  const post = start === "post_effect";
  const ambiguous = variants.length > 1 || ["multiple_explicit", "other_explicit"].includes(start);
  const result = (family, reason, suggestion = "", confidence = suggestion ? "Medium" : "Low") =>
    ({family, reason, suggestion, confidence});
  const targeting = row.supplemental?.communitydragon?.variants?.find(v => v.role === "root")?.targeting;
  if (targeting?.type_data?.__type === "DragDirection")
    return result("Aimed", "CommunityDragon reports drag targeting. Check the time between pressing and releasing.");
  if (/switches between .{1,30} Form and|transforms into Dragon Form/i.test(text) ||
      /^(Transform |Burrow$)/.test(first.ability_name))
    return result("Transformation", "Form switch. Check that at least two icons change together.", "Transformation");
  if (variants.every(v => /^Passive:/i.test(v.raw.rows[0].text) &&
      !v.raw.rows.some(x => /Active[: -]|Toggle:/i.test(x.text))))
    return result("Passive", "No manual active is listed for this slot.");
  if (variants.some(v => v.skill_class?.includes("qwe") || v.skill_class === "skill_aphelios" || v.ability_name === "Wash Brush"))
    return result("Selection", "This slot selects or depends on a spell or weapon. Verify the final cast.");
  if (variants.length > 1 && variants.every(v => v.page_anchor))
    return result("Form-dependent", "Separate ability panels share this slot. Check each form independently.");
  if (first.fields.recharge)
    return result("Ammo", "Stores charges. Check spending a charge while another is recharging.");
  if (/\bToggle:/i.test(text))
    return result("Toggle", "Check activation and deactivation separately.");
  if (/Recast.{0,55}(?:directs|commands|sends .{0,10}clone).{0,48}target location/i.test(text))
    return result("Controllable", "Commands move an existing unit or effect. Count only the initial summon.");
  if (/three times.{0,100}static cooldown between casts/i.test(text))
    return result("Multi-cast", "A short cooldown separates strikes. Check for a blue flash on every strike.", "Standard");
  if (/recast (?:twice|.{0,40}(?:multiple|three|[3-9]) times)|third cast:/i.test(text))
    return result("Multi-cast", "More than one follow-up can occur. Check each strike and the last cooldown.");
  if (/charges up over the cast time|after a [\d.]+-second delay, .{0,28}becomes camouflaged|after [\d.]+ seconds or if an allied champion .{0,45}heals/i.test(active))
    return result("Delayed", "A later state change may delay cooldown. Check the initial dim and time to blue.", "Delayed", "Low");
  const opening = active.split(/\bRecast[: -]/i, 1)[0];
  if (!/steer the beam/i.test(opening) &&
      /\b(?:charges while|charg(?:es?|ing) (?:up )?for (?:up to|a minimum)|if the charge|releases the charge|hold:|release:)/i.test(active))
    return result("Charged", chargeReason(active));
  if (/steer the beam|channel(?:s|ing)? .{0,24}for (?:up to )?[\d.]+ seconds?|\bchannels? (?:for|up to|and|in place)|during the channel|channel-interrupting/i.test(opening))
    return result("Channel", "Check the start of the channel and cancellation separately.");
  if (/\b(?:can (?:be )?recast|recast[: -]|can cast .{1,36} within)/i.test(text) ||
      variants.slice(1).some(v => ["can cast ", "ability to cast ", "ability to use "].some(prefix => text.includes(prefix + v.ability_name)))) {
    const window = text.match(/\b(?:can (?:be )?recast|can cast)[^.]{0,55}?\bwithin (?:the next )?([\d.]+) seconds/i)?.[1];
    const rule = ({"3":"Recast3","5":"Recast"})[window] || "";
    return result("Recast", window ? "Follow-up within " + window + "s. Check manual recast versus expiry." :
      "Follow-up available. Confirm the window, first border and second cooldown.", rule);
  }
  if (/\bempower(?:s|ing)? .{0,16}next (?:basic )?attack\b/i.test(active)) {
    return result("Empowered", "Next attack changes. Check for a dim gray icon and a visible mana bar.", post ? "Empowered" : "");
  }
  if (variants.length > 1)
    return result("Variant", "Multiple versions share the slot. Check the icon and cooldown for each version.");
  if (/next (?:\d|two|three) basic attacks/i.test(active))
    return result("Duration", "Multiple attacks share a buff. Check for a single activation and ignore consumption.");
  if (post && /afterward swinging/i.test(active))
    return result("Delayed", "Check the delay between windup and cooldown.", "Delayed", "Low");
  if (post && /for (?:a duration|[\d.]+ seconds)|for the duration|while .{0,40}active/i.test(active))
    return result("Duration", "Cooldown follows a timed effect. Check for gold at activation and ignore expiry.", "Duration");
  if (post)
    return result("Post-effect", "Cooldown follows the effect. Check the delay and icon before choosing a rule.");
  if (/^Active: .{0,42}(?:empowers |gains |enters |becomes |grants (?:him|her)self|breaks into ).{0,80}for (?:a duration|[\d.]+ seconds)/i.test(active))
    return result("Duration", "Timed self effect. Check gold versus immediate blue on activation.", "Duration", "Low");
  if (ambiguous || !first.fields.cooldown || !/Active:/.test(text))
    return result("Unclear", "The timing or available cast information is inconclusive. Check footage.");
  const simple = start === "on_cast" && !/\b(?:duration|seconds|buff|empower|reset|refund|reduc(?:e|es) .{0,18}cooldown)\b/i.test(active);
  return result("Standard", start === "on_cast" ?
    "On-cast cooldown with no special sequence identified. Check for immediate blue." :
    "No special sequence identified. Cooldown start is unspecified.", "Standard", simple ? "High" : "Medium");
}

function classify(csv, rows) {
  const [header, ...lines] = csv.trim().split(/\r?\n/);
  if (header !== "Champion,Q,W,E,R") throw Error("Unexpected roster format");
  const remaining = new Map();
  for (const row of rows) {
    const id = row.champion + " " + row.slot;
    if (remaining.has(id)) throw Error("Duplicate " + id);
    remaining.set(id, row);
  }
  const cards = [];
  for (const line of lines) {
    const [champion,...baseline] = line.split(",");
    if (baseline.length !== 4) throw Error("Invalid row " + line);
    for (const [i,slot] of [..."QWER"].entries()) {
      const id = champion + " " + slot;
      const row = remaining.get(id);
      if (!row?.wiki?.variants?.length) throw Error("Missing wiki evidence for " + id);
      remaining.delete(id);
      const sources = row.wiki.variants.map(v => {
        const url = new URL(v.page_anchor || v.template_url);
        if (url.origin !== "https://wiki.leagueoflegends.com" || url.username || url.password || !url.pathname.startsWith("/en-us/") ||
            !v.template_revision_id || !v.ability_name || !v.raw.rows.length) throw Error("Invalid evidence for " + id);
        const cd = v.fields.cooldown;
        const tips = (cd?.cdstart_tips || []).map(t => t.text);
        return {name:v.ability_name, link:url.href, revision:v.template_revision_id,
          timing:cd?.cdstart || "unspecified", notes:[...new Set(tips)]};
      });
      cards.push({champion,slot,...predict(row),assigned:baseline[i],sources});
    }
  }
  if (remaining.size) throw Error("Unexpected evidence for " + remaining.keys().next().value);
  return cards;
}

function review(csv) {
  const data = JSON.parse(fs.readFileSync(snapshot, "utf8"));
  // Assignments change as clips are reviewed. Match the wiki evidence to the
  // complete champion/slot roster in classify() independently of rule edits.
  if (data.schema_version !== 1 || data.rows.length !== data.roster_source.champions * 4)
    throw Error("Unexpected snapshot version or size.");
  const cards = classify(csv, data.rows);
  const dir = path.dirname(snapshot);
  fs.writeFileSync(path.join(dir, "ability-review.json"), JSON.stringify(cards, null, 2));
  const columns = ["champion","slot","assigned","family","suggestion","confidence","reason"];
  const quote = s => '"' + s.replaceAll('"','""') + '"';
  const audit = cards.map(c => [...columns.map(k => c[k]), c.sources.map(s=>s.name).join(" / "),
    c.sources.map(s=>s.timing).join(" / "), c.sources[0].link].map(quote).join(","));
  fs.writeFileSync(path.join(dir,"ability-review.csv"), [columns.join(",")+",abilities,timing,wiki",...audit,""].join("\r\n"));
  console.log(cards.length, "slots,", cards.filter(c=>c.assigned).length, "existing assignments");
  return cards;
}
module.exports = {predict, classify, review, snapshot};
