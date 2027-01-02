// Follows VALORANT through the log it writes itself: which state the game is
// in, when rounds start and end, who touches the spike, the map and the
// player's agent. The log has no kills and doesn't say who won a round.

// A full defuse. Letting go and starting again within it is one attempt.
const SPIKE_ATTEMPT_S = 7;

// Folders under /Game/GameModes/ whose modes aren't played in rounds.
const MODES_WITHOUT_ROUNDS = [
  "Deathmatch", "GunGame", "HURM", "NPEV2", "NewPlayerExperience", "ShootingRange", "SnowballFight",
];

// Maps are logged by code name. One released later keeps its code name.
const MAPS = {
  AbilityDraft: "Gauntlet", Bonsai: "Split", Canyon: "Fracture", Duality: "Bind", Foxtrot: "Breeze",
  HURM_Alley: "District", HURM_Bowl: "Kasbah", HURM_Helix: "Drift", HURM_HighTide: "Glitch", HURM_Yard: "Piazza",
  Infinity: "Abyss", Jam: "Lotus", Juliett: "Sunset", NPEV2: "Basic Training", Pitt: "Pearl", Plummet: "Summit",
  Port: "Icebox", Range: "The Range", RangeV2: "The Range", Rook: "Corrode",
  Skirmish_A: "Skirmish A", Skirmish_B: "Skirmish B", Skirmish_C: "Skirmish C",
  Skirmish_D: "Skirmish D", Skirmish_E: "Skirmish E", Triad: "Haven",
};

// Agents are logged by code name. Unknown ones stay out: the same lines also
// name training bots and other characters.
const AGENTS = {
  Aggrobot: "Gekko", BountyHunter: "Fade", Breach: "Breach", Cable: "Deadlock", Cashew: "Tejo", Clay: "Raze",
  Deadeye: "Chamber", Grenadier: "KAY/O", Guide: "Skye", Gumshoe: "Cypher", Hunter: "Sova", Iris: "Miks",
  Killjoy: "Killjoy", Mage: "Harbor", Nox: "Vyse", Pandemic: "Viper", Paprika: "Hush", Phoenix: "Phoenix",
  Pine: "Veto", Rift: "Astra", Sarge: "Brimstone", Sequoia: "Iso", Smonk: "Clove", Sprinter: "Neon",
  Stealth: "Yoru", Terra: "Waylay", Thorne: "Sage", Vampire: "Reyna", Wraith: "Omen", Wushu: "Jett",
};

const KINDS = [
  { op: "define_kind", id: "round_start", category: "info", label: "Round start", glyph: "●" },
  { op: "define_kind", id: "round_end", category: "info", label: "Round end", glyph: "○" },
  { op: "define_kind", id: "match_over", category: "info", label: "Match over", glyph: "■" },
  { op: "define_kind", id: "spike", category: "objective", label: "Spike", glyph: "◆" },
];

// Between matches. Markers keep counting, so that their ids stay unique.
function betweenMatches(markers, in_match = false) {
  return {
    // Null until the log has told.
    in_match,
    markers,
    has_rounds: true,
    // Counted from 1. Round ends carry the real number, so after a restart of
    // the game mid-match it is only off until the first one.
    round: 1,
    // The barriers dropped and the round hasn't ended.
    round_live: false,
    map: null,
    agent: null,
    // The player's own character, such as `Wushu_PC_C_2147428336`.
    pawn: "",
    last_spike: null,
  };
}

// `[2027.01.02-09.35.03:503][ 83]LogCategory: message`, in UTC.
const LINE = /^\[(\d{4})\.(\d\d)\.(\d\d)-(\d\d)\.(\d\d)\.(\d\d):(\d{3})\]\[[ \d]*\]Log(\w+): (.*)$/;

function parseLine(line) {
  const match = LINE.exec(line);
  if (!match) return null;
  const [year, month, day, hour, minute, second, ms] = match.slice(1, 8).map(Number);
  return {
    unix_ms: Date.UTC(year, month - 1, day, hour, minute, second, ms),
    category: match[8],
    message: match[9],
  };
}

function lookUp(table, key) {
  return Object.prototype.hasOwnProperty.call(table, key) ? table[key] : null;
}

function agentOf(pawn) {
  const code = /^(\w+?)_PC_C_/.exec(pawn);
  return code && lookUp(AGENTS, code[1]);
}

function readState(state, message) {
  const change = /Broadcasting state changed to (\w+)/.exec(message);
  if (!change) return state;
  switch (change[1]) {
    case "InGame":
      // A match that was already running keeps its round.
      return state.in_match ? state : { ...state, in_match: true };
    case "TransitionToInGame":
      // Loading: into a match, or back into the same one.
      return state;
    default:
      return betweenMatches(state.markers);
  }
}

function readMap(state, message) {
  if (!message.includes("[Local World: TRUE ")) return;
  const url = /\/Game\/Maps\/([^?\]]*)/.exec(message);
  if (!url) return;
  const mode = /game=\/Game\/GameModes\/([^/]+)\//.exec(message);
  if (mode) state.has_rounds = !MODES_WITHOUT_ROUNDS.includes(mode[1]);
  const code = url[1].split("/").pop();
  state.map = lookUp(MAPS, code) || code;
}

function readPawn(state, message) {
  const pawn = /\w+_PC_C_\d+/.exec(message);
  const agent = pawn && agentOf(pawn[0]);
  if (!agent) return;
  state.pawn = pawn[0];
  state.agent = agent;
}

function marker(state, kind, extra) {
  state.markers += 1;
  return { op: "upsert_marker", id: `${kind}-${state.markers}`, kind, importance: 2, involves_local_player: false, ...extra };
}

function readRound(state, message) {
  const over = /^Match Ended: Completion State: '(\w*)'/.exec(message);
  if (over) {
    state.round_live = false;
    return marker(state, "match_over", {
      label_override: over[1] === "Surrendered" ? "Match over (surrender)" : "Match over",
    });
  }
  if (!state.has_rounds) return null;
  const ended = /OnRoundEnded for round '(\d+)'/.exec(message);
  if (ended) {
    const round = Number(ended[1]) + 1;
    state.round = round + 1;
    state.round_live = false;
    state.last_spike = null;
    return marker(state, "round_end", { label_override: `Round ${round} end` });
  }
  // Logged when the buy phase starts, at server time 0, and again when the
  // barriers drop.
  const started = /Gameplay started at local time .*\(server time ([\d.]+)\)/.exec(message);
  if (!started || Number(started[1]) < 1 || state.round_live) return null;
  state.round_live = true;
  return marker(state, "round_start", { label_override: `Round ${state.round}` });
}

function readSpike(state, message, t_s) {
  // Logged when a plant or defuse starts. Not which one, or whether it was
  // finished.
  const spike = /InternalOnActiveGameplayEffectAdded (\S+) BombInteractionBuff_C$/.exec(message);
  if (!spike) return null;
  const pawn = spike[1];
  if (state.last_spike && state.last_spike.pawn === pawn && t_s - state.last_spike.t_s < SPIKE_ATTEMPT_S) return null;
  state.last_spike = { pawn, t_s };
  const own = pawn === state.pawn;
  const agent = agentOf(pawn);
  return marker(state, "spike", { importance: own ? 5 : 2, involves_local_player: own, ...(agent && { actor: agent }) });
}

function snapshot(state) {
  const { map, agent } = state;
  const facet = (key, label, value) => (value ? [{ key, label, value, value_label: value }] : []);
  return {
    op: "update_snapshot",
    ...(map && {
      card: { title: map, ...(agent && { subtitle: agent }), search_text: [map, agent].filter(Boolean).join(" ") },
    }),
    ...(agent && { metadata_groups: [{ kind: "portrait", title: agent, ...(map && { subtitle: map }) }] }),
    facets: [...facet("map", "Map", map), ...facet("agent", "Agent", agent)],
  };
}

// The newest line of each kind from before Clipline followed the log. They
// only tell where the match stands. The manifest asks for the newest `InGame`
// and the menu states by name: while reconnecting, the newest state is
// `TransitionToInGame`, which doesn't tell.
function catchUp(state, lines) {
  for (const line of lines) {
    const entry = parseLine(line);
    if (!entry) continue;
    if (entry.category === "GameFlowStateManager") {
      // A menu state in between also forgets an earlier match's rounds.
      state = readState(state, entry.message);
    } else if (entry.category === "MapLoadModel") {
      readMap(state, entry.message);
    } else if (entry.category === "PlayerController") {
      readPawn(state, entry.message);
    } else if (entry.category === "ShooterGameState") {
      const ended = /OnRoundEnded for round '(\d+)'/.exec(entry.message);
      if (ended) state.round = Number(ended[1]) + 2;
    }
  }
  return state;
}

function createPlugin() {
  return {
    init() {
      return betweenMatches(0, null);
    },

    step(previous, event, meta) {
      let state = { ...previous };
      const outputs = [];
      const shown = { in_match: state.in_match, map: state.map, agent: state.agent };
      // Tells the host about a changed state, in the order it happened.
      const sync = () => {
        // Also the first time it turns out that no match is running.
        if (shown.in_match !== false && state.in_match === false) outputs.push({ op: "end_match" });
        const started = state.in_match && !shown.in_match;
        if (started) outputs.push({ op: "start_match" }, ...KINDS);
        if (state.in_match && (started || shown.map !== state.map || shown.agent !== state.agent)) {
          outputs.push(snapshot(state));
        }
        Object.assign(shown, { in_match: state.in_match, map: state.map, agent: state.agent });
      };

      if (event.state_lines) {
        state = catchUp(state, event.state_lines);
        sync();
      }
      for (const line of event.lines || []) {
        const entry = parseLine(line);
        if (!entry) continue;
        const t_s = meta.obs_recording_s + (entry.unix_ms - meta.now_unix_ms) / 1000;
        let found = null;
        switch (entry.category) {
          case "GameFlowStateManager":
            state = readState(state, entry.message);
            break;
          case "MapLoadModel":
            readMap(state, entry.message);
            break;
          case "PlayerController":
            readPawn(state, entry.message);
            break;
          case "ShooterGameState":
            found = readRound(state, entry.message);
            break;
          case "AbilitySystem":
            found = readSpike(state, entry.message, t_s);
            break;
        }
        sync();
        // Earlier lines only tell where the match stands.
        if (found && state.in_match && t_s >= 0) outputs.push({ ...found, t_recording_s: t_s });
      }
      return { state, outputs };
    },
  };
}
