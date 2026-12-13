const {test} = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const {predict, classify, snapshot} = require("./classify-league-abilities.cjs");

function spell(text, start = null, extra = {}) {
  const variant = {
    ability_name: "Example", template_revision_id: 1,
    page_anchor: "https://wiki.leagueoflegends.com/en-us/Example",
    raw: {rows: [{text}]}, fields: {cooldown: {cdstart: start}, ...extra},
  };
  return {champion: "Example", slot: "Q", wiki: {variants: [variant]}};
}

test("a repeatable cast with its own cooldown can use Standard", () => {
  const p = predict(spell("Can activate Strike three times with a static cooldown between casts."));
  assert.equal(p.family, "Multi-cast");
  assert.equal(p.suggestion, "Standard");
});
test("a minimum recast delay is not the recast window", () => {
  assert.equal(predict(spell("Can be recast after 3 seconds while active.")).suggestion, "");
  assert.equal(predict(spell("Can be recast within 5 seconds.")).suggestion, "Recast");
});
test("a channel on the second cast is still a recast", () => {
  assert.equal(predict(spell("Can be recast after 1 second. Recast: The caster channels for 2 seconds.")).family, "Recast");
});
test("reject untrusted evidence links", () => {
  const row = spell("Active: Fires");
  row.wiki.variants[0].page_anchor = "https://example.org/en-us/Example";
  assert.throws(() => classify("Champion,Q,W,E,R\nExample,,,,", [row]), /Invalid evidence/);
});
test("charge storage takes priority over next-attack effects", () => {
  assert.equal(predict(spell("Active: Empowers her next basic attack.", null, {recharge:[1]})).family, "Ammo");
});
test("a cooldown on timeout does not prove a release", () => {
  const p = predict(spell("Charges for up to 4 seconds. If the charge completes without reactivation, the spell is cancelled and placed on full cooldown.", "post_effect"));
  assert.equal(p.family, "Charged");
  assert.match(p.reason, /4s.*cancel/i);
  assert.equal(p.suggestion, "");
});
test("missing or conflicting timing cannot be high confidence", () => {
  for (const start of [null, "multiple_explicit"]) {
    assert.notEqual(predict(spell("Active: Fires a projectile.", start)).confidence, "High");
  }
});
test("an assignment survives disagreement and shuffled input", () => {
  const rows = [..."REWQ"].map(slot => ({...spell("Active: Fires a bolt.", "on_cast"),slot}));
  const [q] = classify("Champion,Q,W,E,R\nExample,Duration,,,", rows);
  assert.equal(q.suggestion, "Standard");
  assert.equal(q.assigned, "Duration");
});
test("reject incomplete or duplicate evidence", () => {
  const csv = "Champion,Q,W,E,R\nExample,,,,";
  assert.throws(() => classify(csv, [spell("a")]), /Missing/);
  assert.throws(() => classify(csv, [spell("a"),spell("b")]), /Duplicate/);
});
test("cached roster checks", {skip: !fs.existsSync(snapshot)}, () => {
  const {rows} = JSON.parse(fs.readFileSync(snapshot));
  const byKey = new Map(rows.map(r => [r.champion+r.slot, predict(r)]));
  assert.match(byKey.get("ViQ").reason, /4s.*1\.25s.*cancel.*full cooldown.*3s/i);
  assert.match(byKey.get("GalioW").reason, /2s.*automatic.*interrupt/i);
  for (const [name, family] of Object.entries({
    AatroxQ:"Multi-cast", RivenQ:"Multi-cast", "Lee SinE":"Recast", ThreshQ:"Recast",
    RakanE:"Recast", BlitzcrankE:"Empowered", BraumE:"Duration", RakanQ:"Delayed",
    "Kai'SaE":"Delayed", TwitchQ:"Delayed", NeekoW:"Controllable", ViktorR:"Controllable",
    ViktorE:"Aimed", GnarW:"Form-dependent", EliseR:"Transformation", JinxQ:"Toggle",
    PykeQ:"Charged", ViE:"Ammo", TeemoE:"Passive"
  })) assert.equal(byKey.get(name).family, family, name);
});
