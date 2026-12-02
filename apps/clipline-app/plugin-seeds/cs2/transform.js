// Clipline bundled CS2 Game State Integration plugin (pure synchronous ES2020).
//
// Translates Valve GSI JSON snapshots (with `auth` already stripped by the host)
// into deterministic PluginDataV1 operations (match boundaries, marker kinds,
// markers, round intervals, and card/metadata/facet snapshots).

function createPlugin() {
  "use strict";

  const MAP_NAMES = {
    de_ancient: "Ancient",
    de_anubis: "Anubis",
    de_dust2: "Dust II",
    de_inferno: "Inferno",
    de_mirage: "Mirage",
    de_nuke: "Nuke",
    de_overpass: "Overpass",
    de_train: "Train",
    de_vertigo: "Vertigo",
    cs_italy: "Italy",
    cs_office: "Office",
  };

  const KIND_DEFS = [
    { id: "player_kill", category: "combat", label: "Kill", glyph: "crosshair" },
    { id: "player_death", category: "combat", label: "Death", glyph: "skull" },
    { id: "player_assist", category: "combat", label: "Assist", glyph: "handshake" },
    { id: "multikill", category: "highlight", label: "Multikill", glyph: "flame" },
    { id: "mvp", category: "highlight", label: "MVP", glyph: "star" },
    { id: "bomb_planted", category: "objective", label: "Bomb Planted", glyph: "bomb" },
    { id: "bomb_defused", category: "objective", label: "Bomb Defused", glyph: "shield" },
    { id: "bomb_exploded", category: "objective", label: "Bomb Exploded", glyph: "flame" },
    { id: "round_won", category: "round", label: "Round Won", glyph: "trophy" },
    { id: "round_lost", category: "round", label: "Round Lost", glyph: "flag" },
  ];

  function freshState() {
    return {
      in_match: false,
      kinds_defined: false,
      seq: 0,
      last_self: null,
      prev_post_was_self: false,
      local_name: "",
      local_team: null,
      last_round_phase: null,
      last_bomb: null,
      last_win_team: null,
      death_emitted_this_round: false,
      active_round_id: null,
      active_round_num: null,
      over_round_id: null,
      over_round_num: null,
      last_snapshot_sig: null,
      last_map_name: "",
    };
  }

  function cloneState(s) {
    return {
      in_match: Boolean(s && s.in_match),
      kinds_defined: Boolean(s && s.kinds_defined),
      seq: (s && typeof s.seq === "number") ? s.seq : 0,
      last_self: s && s.last_self ? Object.assign({}, s.last_self) : null,
      prev_post_was_self: Boolean(s && s.prev_post_was_self),
      local_name: (s && typeof s.local_name === "string") ? s.local_name : "",
      local_team: (s && typeof s.local_team === "string") ? s.local_team : null,
      last_round_phase: (s && typeof s.last_round_phase === "string") ? s.last_round_phase : null,
      last_bomb: (s && typeof s.last_bomb === "string") ? s.last_bomb : null,
      last_win_team: (s && typeof s.last_win_team === "string") ? s.last_win_team : null,
      death_emitted_this_round: Boolean(s && s.death_emitted_this_round),
      active_round_id: (s && typeof s.active_round_id === "string") ? s.active_round_id : null,
      active_round_num: (s && typeof s.active_round_num === "number") ? s.active_round_num : null,
      over_round_id: (s && typeof s.over_round_id === "string") ? s.over_round_id : null,
      over_round_num: (s && typeof s.over_round_num === "number") ? s.over_round_num : null,
      last_snapshot_sig: (s && typeof s.last_snapshot_sig === "string") ? s.last_snapshot_sig : null,
      last_map_name: (s && typeof s.last_map_name === "string") ? s.last_map_name : "",
    };
  }

  function formatMapName(raw) {
    if (!raw || typeof raw !== "string") return "Counter-Strike 2";
    const key = raw.trim().toLowerCase();
    if (MAP_NAMES[key]) return MAP_NAMES[key];
    const stripped = key.replace(/^(de_|cs_|ar_|dz_)/, "");
    if (!stripped) return raw.trim();
    return stripped.charAt(0).toUpperCase() + stripped.slice(1);
  }

  function getLocalPlayer(payload) {
    if (!payload || !payload.provider || !payload.player) return null;
    const prov = typeof payload.provider.steamid === "string" ? payload.provider.steamid.trim() : "";
    const pl = typeof payload.player.steamid === "string" ? payload.player.steamid.trim() : "";
    if (!prov || prov !== pl) return null;
    return payload.player;
  }

  function readSelfSnapshot(local) {
    const st = local.state || {};
    const ms = local.match_stats || null;
    return {
      kills: ms && typeof ms.kills === "number" ? ms.kills : 0,
      assists: ms && typeof ms.assists === "number" ? ms.assists : 0,
      deaths: ms && typeof ms.deaths === "number" ? ms.deaths : 0,
      mvps: ms && typeof ms.mvps === "number" ? ms.mvps : 0,
      health: typeof st.health === "number" ? st.health : null,
      round_kills: typeof st.round_kills === "number" ? st.round_kills : 0,
      round_kill_headshots: typeof st.round_killhs === "number" ? st.round_killhs : 0,
      has_stats: ms !== null,
    };
  }

  function nextId(state, prefix) {
    state.seq += 1;
    return prefix + "-" + state.seq;
  }

  function pushMarker(state, outputs, tS, kind, importance, involvesLocal, opts) {
    const extra = opts || {};
    const op = {
      op: "upsert_marker",
      id: nextId(state, kind),
      t_recording_s: tS,
      kind,
      importance,
      involves_local_player: involvesLocal,
    };
    if (extra.label_override) op.label_override = extra.label_override;
    if (involvesLocal && state.local_name) op.actor = state.local_name;
    if (extra.allegiance) op.allegiance = extra.allegiance;
    if (extra.badges && extra.badges.length > 0) op.badges = extra.badges;
    outputs.push(op);
  }

  function maybeEmitSnapshot(state, outputs, payload) {
    if (!state.local_name || !state.last_self || !state.last_self.has_stats) return;
    const mapRaw = payload && payload.map && typeof payload.map.name === "string"
      ? payload.map.name
      : state.last_map_name;
    if (mapRaw) state.last_map_name = mapRaw;
    const mapLabel = formatMapName(mapRaw);
    const ctScore = payload && payload.map && payload.map.team_ct && typeof payload.map.team_ct.score === "number"
      ? payload.map.team_ct.score
      : null;
    const tScore = payload && payload.map && payload.map.team_t && typeof payload.map.team_t.score === "number"
      ? payload.map.team_t.score
      : null;
    const team = state.local_team || "";
    const k = state.last_self.kills;
    const d = state.last_self.deaths;
    const a = state.last_self.assists;
    const mvps = state.last_self.mvps;
    const scoreText = ctScore !== null && tScore !== null ? ctScore + "-" + tScore : "";
    const sig = [mapRaw, state.local_name, team, k, d, a, mvps, scoreText].join("|");
    if (sig === state.last_snapshot_sig) return;
    state.last_snapshot_sig = sig;

    const kda = k + "/" + d + "/" + a;
    const cardStats = [{ label: "K/D/A", value: kda }];
    if (scoreText) cardStats.push({ label: "Score", value: scoreText });

    const subtitle = team ? state.local_name + " · " + team : state.local_name;
    const facets = [];
    if (mapRaw) {
      facets.push({
        key: "map",
        label: "Map",
        value: mapRaw,
        value_label: mapLabel,
      });
    }
    if (team) {
      facets.push({
        key: "team",
        label: "Team",
        value: team,
        value_label: team,
      });
    }

    const detailStats = [
      { label: "Kills", value: String(k) },
      { label: "Deaths", value: String(d) },
      { label: "Assists", value: String(a) },
      { label: "MVPs", value: String(mvps) },
    ];
    if (scoreText) detailStats.push({ label: "Score", value: scoreText });

    outputs.push({
      op: "update_snapshot",
      card: {
        title: mapLabel,
        subtitle,
        stats: cardStats,
        search_text: [mapRaw, mapLabel, state.local_name, team, kda].filter(Boolean).join(" "),
      },
      metadata_groups: [
        {
          kind: "portrait",
          title: state.local_name,
          subtitle: team ? team + " · " + mapLabel : mapLabel,
          stats: detailStats,
        },
      ],
      facets,
    });
  }

  function closeActiveRound(state, outputs, tS, outcomeBadge) {
    if (!state.active_round_id) return;
    const op = {
      op: "upsert_interval",
      id: state.active_round_id,
      t_end_recording_s: tS,
      title: "Round " + state.active_round_num,
      estimated: false,
      exportable: true,
    };
    if (outcomeBadge) {
      op.badges = [outcomeBadge];
    }
    outputs.push(op);
    state.active_round_id = null;
    state.active_round_num = null;
  }

  // Attach an outcome that arrived after the round already closed on its first
  // result snapshot (on a later `over` heartbeat or on `gameover`). Times are
  // omitted, so the closed round's boundaries are left untouched.
  function attachLateOutcome(state, outputs, outcomeBadge) {
    if (!state.over_round_id || !outcomeBadge) return;
    outputs.push({
      op: "upsert_interval",
      id: state.over_round_id,
      title: "Round " + state.over_round_num,
      badges: [outcomeBadge],
    });
  }

  function trackRoundInterval(state, outputs, payload, tS, roundOutcome) {
    const map = payload && payload.map;
    const round = payload && payload.round;
    if (!map || map.phase !== "live" || !round) return;
    const roundNum = typeof map.round === "number" ? map.round + 1 : null;
    if (roundNum === null) return;

    const roundId = "round-" + roundNum;
    if (round.phase === "over") {
      // CS2 may advance `map.round` on the very first result snapshot, so the
      // round that just ended is the *active* one, not the one `map.round`
      // now names. Close it by its stored id the first time the result shows.
      if (state.active_round_id) {
        state.over_round_id = state.active_round_id;
        state.over_round_num = state.active_round_num;
        closeActiveRound(state, outputs, tS, roundOutcome);
      } else {
        // Result-screen heartbeats never move the closed round; they only
        // attach an outcome that arrived after the first result snapshot.
        attachLateOutcome(state, outputs, roundOutcome);
      }
      // No active round means we joined on the result screen: the round was
      // never seen live and its number is ambiguous, so no interval is made.
      // The round_won / round_lost marker still records the outcome.
      return;
    }
    state.over_round_id = null;
    state.over_round_num = null;

    if (state.active_round_id && state.active_round_id !== roundId) {
      closeActiveRound(state, outputs, tS, roundOutcome);
    }
    if (!state.active_round_id) {
      state.active_round_id = roundId;
      state.active_round_num = roundNum;
      outputs.push({
        op: "upsert_interval",
        id: roundId,
        t_start_recording_s: tS,
        title: "Round " + roundNum,
        subtitle: formatMapName(map.name),
        estimated: false,
        exportable: true,
      });
    }
  }

  function rebaselineAfterDrop(state, payload) {
    const round = payload && payload.round;
    if (round) {
      state.last_round_phase = typeof round.phase === "string" ? round.phase : null;
      state.last_bomb = typeof round.bomb === "string" ? round.bomb : null;
      state.last_win_team = typeof round.win_team === "string" ? round.win_team : null;
      if (state.last_round_phase === "freezetime") {
        state.death_emitted_this_round = false;
      }
    }
    const local = getLocalPlayer(payload);
    if (local) {
      if (typeof local.name === "string" && local.name) state.local_name = local.name;
      if (typeof local.team === "string" && local.team) state.local_team = local.team;
      state.last_self = readSelfSnapshot(local);
      state.prev_post_was_self = true;
    } else if (payload && payload.player) {
      state.prev_post_was_self = false;
    }
  }

  return {
    init() {
      return freshState();
    },

    step(prevState, payload, meta) {
      const state = cloneState(prevState);
      const outputs = [];
      const tS = meta && typeof meta.obs_recording_s === "number" ? meta.obs_recording_s : 0.0;
      const dropped = Boolean(meta && meta.telemetry_dropped);

      const mapPhase = payload && payload.map && typeof payload.map.phase === "string"
        ? payload.map.phase
        : null;
      const matchRunning =
        mapPhase === "warmup" || mapPhase === "live" || mapPhase === "intermission";

      if (matchRunning && !state.in_match) {
        state.in_match = true;
        state.last_self = null;
        state.prev_post_was_self = false;
        state.local_team = null;
        state.last_round_phase = null;
        state.last_bomb = null;
        state.last_win_team = null;
        state.death_emitted_this_round = false;
        state.active_round_id = null;
        state.active_round_num = null;
        state.over_round_id = null;
        state.over_round_num = null;
        state.last_snapshot_sig = null;
        state.last_map_name = payload && payload.map && typeof payload.map.name === "string"
          ? payload.map.name
          : "";
        outputs.push({ op: "start_match" });
        for (let i = 0; i < KIND_DEFS.length; i += 1) {
          const def = KIND_DEFS[i];
          outputs.push({
            op: "define_kind",
            id: def.id,
            category: def.category,
            label: def.label,
            glyph: def.glyph,
          });
        }
        state.kinds_defined = true;
      }

      if (state.in_match && dropped) {
        rebaselineAfterDrop(state, payload);
        maybeEmitSnapshot(state, outputs, payload);
        if (!matchRunning) {
          closeActiveRound(state, outputs, tS, null);
          state.in_match = false;
          outputs.push({ op: "end_match" });
        }
        return { state, outputs };
      }

      let roundOutcomeBadge = null;

      if (state.in_match && payload && payload.round) {
        const round = payload.round;
        const phase = typeof round.phase === "string" ? round.phase : "";
        if (phase === "freezetime" && state.last_round_phase !== "freezetime") {
          state.death_emitted_this_round = false;
        }

        const bomb = typeof round.bomb === "string" ? round.bomb : null;
        if (bomb !== state.last_bomb) {
          if (bomb === "planted") {
            pushMarker(state, outputs, tS, "bomb_planted", 5, false, { allegiance: "neutral" });
          } else if (bomb === "defused") {
            pushMarker(state, outputs, tS, "bomb_defused", 7, false, { allegiance: "neutral" });
          } else if (bomb === "exploded") {
            pushMarker(state, outputs, tS, "bomb_exploded", 6, false, { allegiance: "neutral" });
          }
          state.last_bomb = bomb;
        }

        const winner = typeof round.win_team === "string" ? round.win_team : null;
        if (winner !== state.last_win_team) {
          if (winner && state.local_team) {
            const won = state.local_team.toUpperCase() === winner.toUpperCase();
            roundOutcomeBadge = won ? "Won (" + winner + ")" : "Lost (" + winner + ")";
            pushMarker(
              state,
              outputs,
              tS,
              won ? "round_won" : "round_lost",
              won ? 4 : 3,
              true,
              {
                allegiance: won ? "friendly" : "enemy",
                badges: [winner],
              }
            );
          }
          state.last_win_team = winner;
        }
        state.last_round_phase = phase;
      }

      if (state.in_match) {
        trackRoundInterval(state, outputs, payload, tS, roundOutcomeBadge);

        const emitAllowed = mapPhase !== "warmup";
        const local = getLocalPlayer(payload);
        if (!local) {
          if (
            state.prev_post_was_self &&
            payload &&
            payload.player &&
            emitAllowed &&
            !state.death_emitted_this_round &&
            state.last_self &&
            state.last_self.health !== 0
          ) {
            state.death_emitted_this_round = true;
            pushMarker(state, outputs, tS, "player_death", 5, true, { allegiance: "enemy" });
          }
          if (payload && payload.player) {
            state.prev_post_was_self = false;
          }
        } else {
          if (typeof local.name === "string" && local.name) {
            state.local_name = local.name;
          }
          if (typeof local.team === "string" && local.team) {
            state.local_team = local.team;
          }
          const current = readSelfSnapshot(local);
          if (state.last_self && emitAllowed && current.has_stats) {
            const kills = Math.max(0, current.kills - state.last_self.kills);
            const headshots = Math.max(
              0,
              current.round_kill_headshots - state.last_self.round_kill_headshots
            );
            for (let i = 0; i < kills; i += 1) {
              const isHs = i < headshots;
              pushMarker(state, outputs, tS, "player_kill", 6, true, {
                allegiance: "friendly",
                label_override: isHs ? "Headshot Kill" : null,
                badges: isHs ? ["HS"] : [],
              });
            }

            if (
              !state.death_emitted_this_round &&
              (current.deaths > state.last_self.deaths ||
                (current.health === 0 &&
                  state.last_self.health !== null &&
                  state.last_self.health > 0))
            ) {
              state.death_emitted_this_round = true;
              pushMarker(state, outputs, tS, "player_death", 5, true, { allegiance: "enemy" });
            }

            const assists = Math.max(0, current.assists - state.last_self.assists);
            for (let i = 0; i < assists; i += 1) {
              pushMarker(state, outputs, tS, "player_assist", 4, true, { allegiance: "friendly" });
            }

            const mvps = Math.max(0, current.mvps - state.last_self.mvps);
            for (let i = 0; i < mvps; i += 1) {
              pushMarker(state, outputs, tS, "mvp", 7, true, { allegiance: "friendly" });
            }

            if (current.round_kills >= 3 && state.last_self.round_kills < 3) {
              pushMarker(state, outputs, tS, "multikill", 7, true, {
                allegiance: "friendly",
                label_override: current.round_kills + "K Multikill",
                badges: [String(current.round_kills)],
              });
            }
          }
          state.last_self = current;
          state.prev_post_was_self = true;
          maybeEmitSnapshot(state, outputs, payload);
        }
      }

      if (state.in_match && !matchRunning) {
        if (state.active_round_id) {
          closeActiveRound(state, outputs, tS, roundOutcomeBadge);
        } else {
          // The final round closed on its first result snapshot; the winner
          // may only arrive now, on `gameover`.
          attachLateOutcome(state, outputs, roundOutcomeBadge);
        }
        state.over_round_id = null;
        state.over_round_num = null;
        state.in_match = false;
        outputs.push({ op: "end_match" });
      }

      return { state, outputs };
    },
  };
}
