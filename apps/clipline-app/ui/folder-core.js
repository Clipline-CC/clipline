// Pure folder rules: which clips a folder holds, when it shows up in a filtered
// Library, and how drag and drop changes its order. DOM-free so Boa can run it.
var FolderCore = (() => {
  const MAX_NAME_CHARS = 80;
  const MAX_EXPORT_CLIPS = 64;

  // Same key as the backend: Unicode lowercase of the trimmed name.
  const nameKey = (name) => String(name || "").trim().toLowerCase();

  const find = (folders, name) => {
    const key = nameKey(name);
    return folders.find((folder) => folder.key === key) || null;
  };

  // Returns what is wrong with a new name, or "" when it can be used.
  const nameProblem = (input, folders, currentName = "") => {
    const name = String(input || "").trim();
    if (!name) return "Enter a folder name.";
    if ([...name].length > MAX_NAME_CHARS) return `Use at most ${MAX_NAME_CHARS} characters.`;
    const taken = find(folders, name);
    if (taken && taken.key !== nameKey(currentName)) return `There’s already a folder called “${taken.name}”.`;
    return "";
  };

  const sharedValue = (values, mixed) => {
    const unique = new Set(values.map((value) => value || ""));
    return unique.size > 1 ? mixed : values[0] || null;
  };

  const memberOrder = (clip) => Number(clip.group.order) || 0;

  // Joins the saved folders with the clips that name them. A clip can name a
  // folder the store doesn't list yet (an old group, or a clip that Undo brought
  // back); it is shown the way the backend will save it.
  const build = (stored, clips) => {
    const byKey = new Map();
    const add = (name, { pinned = true, favorite = false, created_unix = 0 } = {}) => {
      const key = nameKey(name);
      if (!key) return null;
      if (!byKey.has(key)) {
        byKey.set(key, { key, name, pinned, favorite, created_unix, members: [] });
      }
      return byKey.get(key);
    };
    for (const folder of stored || []) add(folder.name, folder);
    for (const clip of clips || []) {
      const folder = clip && clip.group ? add(clip.group.name) : null;
      if (folder) folder.members.push(clip);
    }
    const folders = [...byKey.values()];
    for (const folder of folders) {
      const { members } = folder;
      members.sort((left, right) => memberOrder(left) - memberOrder(right)
        || (Number(left.modified_unix) || 0) - (Number(right.modified_unix) || 0));
      folder.duration_s = members.reduce((sum, clip) =>
        sum + (Number(clip.duration_s) || Number(clip.markers && clip.markers.duration_s) || 0), 0);
      folder.size_mb = members.reduce((sum, clip) => sum + (Number(clip.size_mb) || 0), 0);
      folder.modified_unix = members.reduce(
        (latest, clip) => Math.max(latest, Number(clip.modified_unix) || 0),
        members.length ? 0 : Number(folder.created_unix) || 0,
      );
      // The gallery can arrange by game or session: a mixed folder gets its own bucket.
      const gameName = sharedValue(members.map((clip) => clip.game && clip.game.name), "Multiple games");
      folder.game = gameName ? { name: gameName } : null;
      folder.session = sharedValue(members.map((clip) => clip.session), "Multiple sessions");
    }
    return folders.sort((left, right) => left.name.localeCompare(right.name));
  };

  // A narrowed Library lists clips from everywhere, so a folder is only a result
  // itself when its own name or star matches.
  const matches = (folder, filters, { search = "", hasToken = false } = {}) => {
    if (filters.kind !== "all" && filters.kind !== "folder") return false;
    if (filters.marked || hasToken) return false;
    if (filters.favorite && !folder.favorite) return false;
    return !search || folder.key.includes(nameKey(search));
  };

  const inFolder = (clip, name) => Boolean(clip.group) && nameKey(clip.group.name) === nameKey(name);

  const movable = (clips, name) => clips.filter((clip) => clip && clip.path && !inFolder(clip, name));

  // Puts `moving` before or after `target`, keeping their own relative order.
  const reorder = (paths, moving, target, after) => {
    const taken = new Set(moving);
    if (taken.has(target) || !paths.includes(target)) return paths.slice();
    const rest = paths.filter((path) => !taken.has(path));
    const at = rest.indexOf(target) + (after ? 1 : 0);
    return [...rest.slice(0, at), ...paths.filter((path) => taken.has(path)), ...rest.slice(at)];
  };

  const step = (paths, path, delta) => {
    const from = paths.indexOf(path);
    const to = from + delta;
    if (from < 0 || to < 0 || to >= paths.length) return paths.slice();
    const out = paths.slice();
    out.splice(to, 0, out.splice(from, 1)[0]);
    return out;
  };

  // Earlier exports in the folder are left out of the next one.
  const exportState = (folder, kindOf) => {
    const count = folder.members.filter((clip) => kindOf(clip) !== "compilation").length;
    if (!count) return { count, problem: "There are no clips to export." };
    if (count > MAX_EXPORT_CLIPS) {
      return { count, problem: `An export can have at most ${MAX_EXPORT_CLIPS} clips. This folder has ${count}.` };
    }
    return { count, problem: "" };
  };

  return Object.freeze({
    nameKey, find, nameProblem, build, matches, inFolder, movable, reorder, step, exportState,
  });
})();
