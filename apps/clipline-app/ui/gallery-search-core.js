// Pure Library search-token matching. Keep this DOM-free so prefix/value
// suggestions and clip facet matching can be exercised in Boa without a DOM.
var GallerySearchCore = (() => {
  const RESERVED_NATIVE_KEYS = new Set(["lol-type", "loltype", "lol_type"]);
  const RESERVED_NATIVE_PREFIXES = new Set(["lol type", "loltype"]);
  const LEAGUE_PRODUCER_ID = "league_of_legends";

  let activeFilters = Object.freeze([]);

  const normalize = (text) => String(text || "").trim().toLowerCase().replace(/\s+/g, " ");

  const filterIdFor = (producerId, key) => `${producerId}::${key}`;

  const isSafeFacetKey = (key) => /^[a-z0-9][a-z0-9_-]{0,63}$/.test(key);

  const isReservedForOtherProducer = (producerId, key, prefix = "") => {
    if (producerId === LEAGUE_PRODUCER_ID) return false;
    if (RESERVED_NATIVE_KEYS.has(key)) return true;
    if (prefix && RESERVED_NATIVE_PREFIXES.has(prefix)) return true;
    return false;
  };

  const formatDefaultChipLabel = (key) => String(key || "")
    .split(/[-_]+/)
    .filter(Boolean)
    .map((part) => `${part[0].toUpperCase()}${part.slice(1)}`)
    .join(" ");

  const mergeValueEntry = (values, seenLower, rawValue, rawLabel) => {
    const value = String(rawValue || "").trim();
    const label = String(rawLabel || value).trim();
    if (!value || !label) return;
    const key = value.toLowerCase();
    if (seenLower.has(key)) return;
    seenLower.add(key);
    values.push(Object.freeze({ value, label }));
  };

  const claimPrefixes = (rawPrefixes, producerId, gameKey, claimedPrefixes) => {
    const out = [];
    let collided = false;
    for (const raw of rawPrefixes) {
      const base = normalize(raw).replace(/:/g, "");
      if (!base || isReservedForOtherProducer(producerId, "", base)) continue;
      if (!claimedPrefixes.has(base)) {
        claimedPrefixes.add(base);
        out.push(base);
        continue;
      }
      collided = true;
      const gameQualified = gameKey ? normalize(`${gameKey} ${base}`) : "";
      if (gameQualified && !claimedPrefixes.has(gameQualified)) {
        claimedPrefixes.add(gameQualified);
        out.push(gameQualified);
        continue;
      }
      const producerQualified = normalize(`${producerId} ${base}`);
      if (producerQualified && !claimedPrefixes.has(producerQualified)) {
        claimedPrefixes.add(producerQualified);
        out.push(producerQualified);
      }
    }
    return { prefixes: out, collided };
  };

  const buildRegistry = (plugins = [], clips = []) => {
    const pluginList = Array.isArray(plugins) ? plugins : [];
    const clipList = Array.isArray(clips) ? clips : [];

    // Collect present clip values per `(producerId, key)` in one pass.
    // League legacy queue categories map onto `league_of_legends::lol-type`.
    const presentById = new Map();
    const storedMetaById = new Map();

    const recordPresent = (producerId, gameKey, gameName, key, chipLabel, value, valueLabel) => {
      const cleanProducer = String(producerId || "").trim();
      const cleanKey = String(key || "").trim().toLowerCase();
      const cleanValue = String(value || "").trim();
      const cleanLabel = String(valueLabel || cleanValue).trim();
      if (!cleanProducer || !isSafeFacetKey(cleanKey) || !cleanValue) return;
      if (isReservedForOtherProducer(cleanProducer, cleanKey)) return;
      const id = filterIdFor(cleanProducer, cleanKey);
      let entry = presentById.get(id);
      if (!entry) {
        entry = { values: [], seenLower: new Set() };
        presentById.set(id, entry);
      }
      mergeValueEntry(entry.values, entry.seenLower, cleanValue, cleanLabel);
      if (!storedMetaById.has(id)) {
        storedMetaById.set(id, {
          id,
          producerId: cleanProducer,
          gameKey: String(gameKey || cleanProducer).trim().toLowerCase(),
          gameName: String(gameName || gameKey || cleanProducer).trim(),
          key: cleanKey,
          chipLabel: String(chipLabel || formatDefaultChipLabel(cleanKey)).trim(),
        });
      }
    };

    for (const clip of clipList) {
      if (!clip || typeof clip !== "object") continue;
      if (clip.game && clip.game.id === LEAGUE_PRODUCER_ID) {
        const category = clip.game.queue && clip.game.queue.category
          ? String(clip.game.queue.category).trim()
          : "unknown";
        const label = clip.game.queue && clip.game.queue.label
          ? String(clip.game.queue.label).trim()
          : category;
        recordPresent(
          LEAGUE_PRODUCER_ID,
          LEAGUE_PRODUCER_ID,
          "League of Legends",
          "lol-type",
          "LoL Type",
          category,
          label,
        );
      }
      const ps = clip.plugin_summary;
      if (ps && typeof ps === "object" && Array.isArray(ps.facets)) {
        const producerId = String(ps.producer_id || "").trim();
        const gameKey = String(ps.game_key || producerId).trim().toLowerCase();
        const gameName = String(ps.game_name || gameKey || producerId).trim();
        for (const facet of ps.facets) {
          if (!facet || typeof facet !== "object") continue;
          recordPresent(
            producerId,
            gameKey,
            gameName,
            facet.key,
            facet.label,
            facet.value,
            facet.value_label,
          );
        }
      }
    }

    const claimedPrefixes = new Set();
    const registeredIds = new Set();
    const filters = [];

    // Pass 1: Manifest-declared facets in deterministic catalog order.
    for (const plugin of pluginList) {
      if (!plugin || typeof plugin !== "object") continue;
      const producerId = String(plugin.id || "").trim();
      if (!producerId) continue;
      const gameKey = String(plugin.game_key || producerId).trim().toLowerCase();
      const gameName = String(plugin.name || gameKey || producerId).trim();
      const facets = plugin.presentation && Array.isArray(plugin.presentation.search_facets)
        ? plugin.presentation.search_facets
        : [];
      for (const spec of facets) {
        if (!spec || typeof spec !== "object") continue;
        const key = String(spec.key || "").trim().toLowerCase();
        if (!isSafeFacetKey(key) || isReservedForOtherProducer(producerId, key)) continue;
        const id = filterIdFor(producerId, key);
        if (registeredIds.has(id)) continue;

        const rawPrefixes = Array.isArray(spec.prefixes) && spec.prefixes.length
          ? spec.prefixes
          : [key];
        const { prefixes, collided } = claimPrefixes(rawPrefixes, producerId, gameKey, claimedPrefixes);
        if (!prefixes.length) continue;

        const baseChipLabel = String(spec.chip_label || spec.chipLabel || formatDefaultChipLabel(key)).trim();
        const chipLabel = collided && gameName && !baseChipLabel.toLowerCase().startsWith(gameName.toLowerCase())
          ? `${gameName} ${baseChipLabel}`
          : baseChipLabel;

        const values = [];
        const seenLower = new Set();
        if (Array.isArray(spec.values)) {
          for (const item of spec.values) {
            if (!item || typeof item !== "object") continue;
            mergeValueEntry(values, seenLower, item.value, item.label);
          }
        }
        const present = presentById.get(id);
        if (present) {
          for (const item of present.values) {
            mergeValueEntry(values, seenLower, item.value, item.label);
          }
        }
        const presentValues = present ? present.values.map((item) => item.value) : [];
        const hint = typeof spec.hint === "string" && spec.hint.trim()
          ? spec.hint.trim()
          : values.slice(0, 3).map((item) => item.label).join(", ");

        registeredIds.add(id);
        filters.push(Object.freeze({
          id,
          producerId,
          gameKey,
          key,
          chipLabel,
          prefixes: Object.freeze(prefixes),
          hint,
          values: Object.freeze(values),
          presentValues: Object.freeze(presentValues),
          source: producerId === LEAGUE_PRODUCER_ID && key === "lol-type"
            ? "native_league_queue"
            : "plugin_facet",
        }));
      }
    }

    // Pass 2: Stored clip facets from uninstalled/undeclared producers, sorted
    // deterministically by `(producerId, key)` so order never depends on clip order.
    const dynamicMeta = [...storedMetaById.values()]
      .filter((meta) => !registeredIds.has(meta.id))
      .sort((a, b) => a.producerId.localeCompare(b.producerId) || a.key.localeCompare(b.key));

    for (const meta of dynamicMeta) {
      const { prefixes, collided } = claimPrefixes([meta.key], meta.producerId, meta.gameKey, claimedPrefixes);
      if (!prefixes.length) continue;
      const present = presentById.get(meta.id);
      const values = present ? present.values.slice() : [];
      const presentValues = values.map((item) => item.value);
      const chipLabel = collided && meta.gameName && !meta.chipLabel.toLowerCase().startsWith(meta.gameName.toLowerCase())
        ? `${meta.gameName} ${meta.chipLabel}`
        : meta.chipLabel;
      const hint = values.slice(0, 3).map((item) => item.label).join(", ");

      registeredIds.add(meta.id);
      filters.push(Object.freeze({
        id: meta.id,
        producerId: meta.producerId,
        gameKey: meta.gameKey,
        key: meta.key,
        chipLabel,
        prefixes: Object.freeze(prefixes),
        hint,
        values: Object.freeze(values),
        presentValues: Object.freeze(presentValues),
        source: meta.producerId === LEAGUE_PRODUCER_ID && meta.key === "lol-type"
          ? "native_league_queue"
          : "plugin_facet",
      }));
    }

    return Object.freeze(filters);
  };

  const setRegistry = (registry) => {
    activeFilters = Array.isArray(registry) ? Object.freeze(registry.slice()) : Object.freeze([]);
    return activeFilters;
  };

  const filters = () => activeFilters;

  const filterByKey = (idOrKey) => {
    if (!idOrKey) return null;
    const raw = String(idOrKey);
    return activeFilters.find((item) => item.id === raw)
      || activeFilters.find((item) => item.key === raw)
      || null;
  };

  const inspect = (text) => {
    const trimmed = String(text || "").replace(/^\s+/, "");
    const lower = trimmed.toLowerCase();
    if (!trimmed) {
      return {
        kind: "empty",
        filterId: null,
        filterKey: null,
        producerId: null,
        valueDraft: "",
        remainder: "",
        matchedFilters: activeFilters.slice(),
      };
    }

    // Check longest `prefix:` match first so qualified prefixes like `cs2 mode:` win.
    let bestValueMatch = null;
    for (const filter of activeFilters) {
      for (const prefix of filter.prefixes) {
        const colon = `${prefix}:`;
        if (lower.startsWith(colon) && (!bestValueMatch || colon.length > bestValueMatch.colonLen)) {
          bestValueMatch = {
            colonLen: colon.length,
            filter,
            valueDraft: trimmed.slice(colon.length).replace(/^\s+/, ""),
          };
        }
      }
    }
    if (bestValueMatch) {
      return {
        kind: "values",
        filterId: bestValueMatch.filter.id,
        filterKey: bestValueMatch.filter.key,
        producerId: bestValueMatch.filter.producerId,
        valueDraft: bestValueMatch.valueDraft,
        remainder: "",
        matchedFilters: [bestValueMatch.filter],
      };
    }

    // Collect ONLY filters whose prefix matches the partial input; keep `remainder`
    // intact so free-text search continues filtering while suggestions are shown.
    const matched = [];
    for (const filter of activeFilters) {
      const matchesPrefix = filter.prefixes.some((prefix) =>
        prefix.startsWith(lower) || (lower.startsWith(prefix) && lower.length <= prefix.length + 1),
      );
      if (matchesPrefix) matched.push(filter);
    }
    if (matched.length) {
      return {
        kind: "filters",
        filterId: matched[0].id,
        filterKey: matched[0].key,
        producerId: matched[0].producerId,
        valueDraft: "",
        remainder: trimmed,
        matchedFilters: matched,
      };
    }

    return {
      kind: "query",
      filterId: null,
      filterKey: null,
      producerId: null,
      valueDraft: "",
      remainder: trimmed,
      matchedFilters: [],
    };
  };

  const matchingFilters = (text) => {
    const state = inspect(text);
    if (state.kind === "empty" || state.kind === "filters") return state.matchedFilters.slice();
    return [];
  };

  const matchingValues = (filterIdOrKey, draft, presentValues) => {
    const filter = filterByKey(filterIdOrKey);
    if (!filter) return [];
    const present = Array.isArray(presentValues)
      ? presentValues
      : (presentValues === undefined ? filter.presentValues : null);
    const presentLower = present && present.length
      ? new Set(present.map((v) => String(v || "").toLowerCase()))
      : null;
    const query = normalize(draft);
    return filter.values.filter((item) => {
      const valueLower = item.value.toLowerCase();
      if (presentLower && !presentLower.has(valueLower)) return false;
      if (!query) return true;
      const labelLower = item.label.toLowerCase();
      return labelLower === query
        || valueLower === query
        || labelLower.startsWith(query)
        || valueLower.startsWith(query)
        || labelLower.split(/[\s/]+/).some((part) => part.startsWith(query));
    });
  };

  const valueById = (filterIdOrKey, value) => {
    const filter = filterByKey(filterIdOrKey);
    if (!filter || value == null) return null;
    const target = String(value).toLowerCase();
    return filter.values.find((item) => item.value.toLowerCase() === target) || null;
  };

  const chipText = (filterIdOrKey, value) => {
    const filter = filterByKey(filterIdOrKey);
    if (!filter) return "";
    if (!value) return `${filter.chipLabel}:`;
    const item = valueById(filter.id, value);
    return item ? `${filter.chipLabel}: ${item.label}` : `${filter.chipLabel}: ${value}`;
  };

  const tokenIdentity = (token) => {
    if (!token || !token.value) return "";
    const producer = String(token.producerId || "");
    const key = String(token.key || "");
    return `${producer}::${key}=${String(token.value)}`;
  };

  const clipMatchesFacet = (clip, token) => {
    if (!token || !token.value) return true;
    if (!clip || typeof clip !== "object") return false;
    const producerId = String(token.producerId || "").trim();
    const key = String(token.key || "").trim().toLowerCase();
    const targetLower = String(token.value).trim().toLowerCase();

    if (producerId === LEAGUE_PRODUCER_ID && key === "lol-type") {
      if (!clip.game || clip.game.id !== LEAGUE_PRODUCER_ID) return false;
      const category = clip.game.queue && clip.game.queue.category
        ? String(clip.game.queue.category).trim().toLowerCase()
        : "unknown";
      return category === targetLower;
    }

    const ps = clip.plugin_summary;
    if (!ps || typeof ps !== "object" || !Array.isArray(ps.facets)) return false;
    if (producerId && String(ps.producer_id || "").trim() !== producerId) return false;
    return ps.facets.some((facet) =>
      facet
      && String(facet.key || "").trim().toLowerCase() === key
      && String(facet.value || "").trim().toLowerCase() === targetLower,
    );
  };

  const clipSearchHaystackExtras = (clip) => {
    const ps = clip && clip.plugin_summary;
    if (!ps || typeof ps !== "object") return "";
    const parts = [];
    if (ps.card && typeof ps.card === "object") {
      if (typeof ps.card.search_text === "string" && ps.card.search_text.trim()) {
        parts.push(ps.card.search_text.trim());
      }
      if (typeof ps.card.title === "string" && ps.card.title.trim()) {
        parts.push(ps.card.title.trim());
      }
      if (typeof ps.card.subtitle === "string" && ps.card.subtitle.trim()) {
        parts.push(ps.card.subtitle.trim());
      }
    }
    if (Array.isArray(ps.facets)) {
      for (const facet of ps.facets) {
        if (!facet || typeof facet !== "object") continue;
        if (facet.value_label) parts.push(String(facet.value_label));
        if (facet.value) parts.push(String(facet.value));
      }
    }
    return parts.join(" ");
  };

  // ---- quick filter chips ---------------------------------------------------
  // Kind chips (All / Replays / Sessions / Trims / Groups) are single-select;
  // Favorites and Has markers are independent toggles that combine with a kind.
  const KIND_CHIPS = Object.freeze(["all", "replay", "session", "trim", "group"]);
  const TOGGLE_CHIPS = Object.freeze({ favorite: "favorite", marked: "marked" });
  const KIND_LABELS = Object.freeze({
    replay: "Replays",
    session: "Sessions",
    trim: "Trims",
    group: "Groups",
  });

  const initialQuickFilters = () => ({ kind: "all", favorite: false, marked: false });

  const applyQuickChip = (state, chip) => {
    const next = { ...initialQuickFilters(), ...(state || {}) };
    if (KIND_CHIPS.includes(chip)) next.kind = chip;
    else if (Object.prototype.hasOwnProperty.call(TOGGLE_CHIPS, chip)) next[chip] = !next[chip];
    return next;
  };

  const hasActiveQuickFilters = (state) => {
    const filters = { ...initialQuickFilters(), ...(state || {}) };
    return filters.kind !== "all" || filters.favorite || filters.marked;
  };

  // `helpers.kindOf(clip)` / `helpers.markerCount(clip)` keep this file free of
  // the player core; `helpers.inGroup` is true while testing a group's members.
  const clipPassesQuickFilters = (clip, state, helpers = {}) => {
    const filters = { ...initialQuickFilters(), ...(state || {}) };
    if (filters.kind === "group" && !helpers.inGroup) return false;
    if (filters.kind === "replay" || filters.kind === "session" || filters.kind === "trim") {
      if (typeof helpers.kindOf !== "function" || helpers.kindOf(clip) !== filters.kind) return false;
    }
    if (filters.favorite && !(clip && clip.favorite)) return false;
    if (filters.marked) {
      if (typeof helpers.markerCount !== "function" || !helpers.markerCount(clip)) return false;
    }
    return true;
  };

  // Names every active constraint so an empty result can say what to relax.
  const describeQuickFilters = (state, { search = "", token = "" } = {}) => {
    const filters = { ...initialQuickFilters(), ...(state || {}) };
    const out = [];
    if (KIND_LABELS[filters.kind]) out.push(KIND_LABELS[filters.kind]);
    if (filters.favorite) out.push("Favorites");
    if (filters.marked) out.push("Has markers");
    const tokenText = String(token || "").trim();
    if (tokenText) out.push(tokenText);
    const query = String(search || "").trim();
    if (query) out.push(`\u201c${query}\u201d`);
    return out;
  };

  // Game-neutral by construction; installed plugins add their own facet names.
  const searchPlaceholder = () => {
    const names = [];
    for (const filter of activeFilters) {
      const label = String(filter.chipLabel || "").trim().toLowerCase();
      // Single-word facet names read naturally in a sentence ("map, team"); skip the rest.
      if (label && !/\s/.test(label) && !names.includes(label)) names.push(label);
      if (names.length === 2) break;
    }
    return `Search clips, games${names.length ? `, ${names.join(", ")}` : ""}\u2026`;
  };

  return Object.freeze({
    initialQuickFilters,
    applyQuickChip,
    hasActiveQuickFilters,
    clipPassesQuickFilters,
    describeQuickFilters,
    searchPlaceholder,
    buildRegistry,
    setRegistry,
    filters,
    inspect,
    matchingFilters,
    matchingValues,
    valueById,
    chipText,
    filterByKey,
    tokenIdentity,
    clipMatchesFacet,
    clipSearchHaystackExtras,
  });
})();
