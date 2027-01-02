// Settings -> Games: opt-in Developer Mode local plugin management, GitHub plugin install/update/remove,
// & bounded worker log viewer. Kept separate from `settings-game-plugins.js` so generic plugin rendering stays strictly declarative.

var devPluginState = {
  enabled: false,
  folder: null,
  status: "disabled",
  active: null,
  pending_approval: null,
  error: null,
  installed_github_plugins: [],
  pending_github_approvals: [],
};

var devPluginLogs = [];
// One GitHub request runs at a time (the backend is single-flight too).
var devGithubRequest = null; // { kind: "install" } | { kind: "check", producerId }
var devGithubError = null;
// producer_id -> commit sha a Check update just confirmed as the latest.
var devGithubUpToDate = Object.create(null);

const DEV_PLUGIN_EXTRA_EXE_WARNING =
  "Note: sessions matched on additional executables declared alongside cs2.exe will still be attributed to Counter-Strike 2 in Library and Cloud.";

function applyDevPluginState(next) {
  if (!next || typeof next !== "object") return;
  devPluginState = {
    enabled: Boolean(next.enabled),
    folder: typeof next.folder === "string" && next.folder.trim() ? next.folder : null,
    status: typeof next.status === "string" ? next.status : "disabled",
    active: next.active || null,
    pending_approval: next.pending_approval || null,
    error: typeof next.error === "string" && next.error ? next.error : null,
    installed_github_plugins: Array.isArray(next.installed_github_plugins) ? next.installed_github_plugins : [],
    pending_github_approvals: Array.isArray(next.pending_github_approvals) ? next.pending_github_approvals : [],
  };
  if (!devPluginState.enabled) {
    devGithubError = null;
    devGithubUpToDate = Object.create(null);
  }
  renderDevPluginPanel();
}

function devPluginStatusSummary(state = devPluginState) {
  if (!state.enabled) return "Developer Mode is off. Only built-in and bundled trackers run.";
  if (state.status === "active" && state.active) {
    const telemetry = state.active.snapshot ? ` · ${devTelemetryDetails(state.active.snapshot)}` : "";
    return `Active: ${state.active.game_name} (${state.active.producer_id} v${state.active.version}) — Unreviewed local plugin${telemetry}`;
  }
  if (state.status === "pending_approval" && state.pending_approval) {
    const snap = state.pending_approval.snapshot;
    return `Approval required for ${snap.producer_id} before activating local code.`;
  }
  if (state.status === "error") {
    return "Local plugin could not be loaded. Built-in trackers remain active.";
  }
  return "Select a local plugin folder containing clipline-plugin.json and transform.js, or install a plugin from GitHub.";
}

function devTelemetryDetails(snapshot) {
  const spec = snapshot.telemetry_spec || {};
  const type = spec.type || snapshot.telemetry_source;
  let details;
  switch (type) {
    case "cs2_gsi":
      return "CS2 Game State Integration";
    case "loopback_http_push": {
      if (!spec.type) return "Local HTTP Push";
      const auth = spec.auth_mode === "body_token"
        ? `body token at ${JSON.stringify(spec.body_token_pointer)}`
        : "bearer header";
      details = `Local HTTP Push (${auth})`;
      if (spec.ack_unauthorized_200) details += ", returns HTTP 200 for unauthorized requests";
      break;
    }
    case "log_file_tail": {
      if (!spec.type) return "Local Log File Tail";
      const roots = {
        local_appdata: "Local AppData", appdata: "AppData",
        documents: "Documents", steam_library: "Steam Library",
      };
      const locations = (spec.known_locations || []).map(
        loc => `${roots[loc.root]} / ${loc.rel}/${loc.filename_glob}`
      );
      const prefixes = (spec.line_prefixes || []).map(prefix => JSON.stringify(prefix)).join(", ");
      details = `Local Log File Tail (prefixes [${prefixes}], locations ${locations.join(", ") || "manual browse"})`;
      if (spec.line_format === "unreal") details += ", after Unreal timestamps";
      if (spec.state_prefixes?.length) {
        details += `, newest line with each of [${spec.state_prefixes.map(prefix => JSON.stringify(prefix)).join(", ")}] from up to 64 MiB back`;
      }
      if (spec.backscan_bytes > 0) details += `, backscan up to ${spec.backscan_bytes} bytes`;
      break;
    }
    default:
      return type || "none";
  }
  return spec.setup_hint ? `${details}, setup ${JSON.stringify(spec.setup_hint)}` : details;
}

const MATCH_RECORDING_PERMISSION = "Can start and stop full recordings of your matches while this game is set to Full matches";

function devPermissionChangeItems(diff, prefix = "") {
  const items = [];
  if (Array.isArray(diff.added_executables) && diff.added_executables.length) {
    items.push(`${prefix}Executables: ${diff.added_executables.join(", ")}`);
  }
  if (Array.isArray(diff.added_remote_image_origins) && diff.added_remote_image_origins.length) {
    items.push(`${prefix}Remote image origins: ${diff.added_remote_image_origins.join(", ")}`);
  }
  if (Array.isArray(diff.telemetry_source_changed) && diff.telemetry_source_changed.length === 2) {
    items.push(`${prefix}Telemetry source changed: ${diff.telemetry_source_changed[0]} -> ${diff.telemetry_source_changed[1]}`);
  }
  if (Array.isArray(diff.recording_mode_changed) && diff.recording_mode_changed.length === 2) {
    items.push(`${prefix}Recording mode changed: ${diff.recording_mode_changed[0]} -> ${diff.recording_mode_changed[1]}`);
  }
  if (diff.match_recording_added && !diff.is_initial_grant) items.push(prefix + MATCH_RECORDING_PERMISSION);
  return items;
}

function renderDevPluginApprovalPanel(state = devPluginState) {
  const panel = $("dev-plugin-approval-panel");
  if (!panel) return;
  const pending = state.enabled ? state.pending_approval : null;
  panel.hidden = !pending;
  if (!pending) return;

  const titleEl = $("dev-plugin-approval-title");
  const listEl = $("dev-plugin-approval-list");
  const warnEl = $("dev-plugin-approval-warning");
  const approveBtn = $("dev-plugin-approve");
  const snap = pending.snapshot || {};
  const diff = pending.diff || {};

  if (titleEl) {
    titleEl.textContent = diff.is_initial_grant
      ? `Approve local plugin permissions (${snap.producer_id || "local"})`
      : `Permissions changed on reload (${snap.producer_id || "local"})`;
  }

  if (listEl) {
    listEl.replaceChildren();
    const items = [];
    if (diff.is_initial_grant) {
      items.push(`Plugin ID: ${snap.producer_id || "unknown"} (game: ${snap.game_name || snap.game_key || "unknown"})`);
      items.push(`Folder: ${snap.canonical_folder_path || ""}`);
      items.push(`Telemetry source: ${devTelemetryDetails(snap)}`);
      items.push(`Recording mode: ${snap.recording_mode || "replays_only"}`);
      if (snap.match_recording) items.push(MATCH_RECORDING_PERMISSION);
    } else if (diff.identity_or_folder_changed) {
      items.push(`Plugin identity or folder changed (${snap.producer_id || "unknown"})`);
    }
    items.push(...devPermissionChangeItems(diff));
    for (const text of items) {
      const li = document.createElement("li");
      li.textContent = text;
      listEl.appendChild(li);
    }
  }

  if (warnEl) {
    const showExtraWarn = Boolean(diff.extra_exe_attribution_warning);
    warnEl.hidden = !showExtraWarn;
    warnEl.textContent = showExtraWarn ? DEV_PLUGIN_EXTRA_EXE_WARNING : "";
  }

  if (approveBtn) {
    approveBtn.dataset.candidateId = String(pending.candidate_id);
  }
}

function renderDevPluginLogs(entries = devPluginLogs) {
  const list = $("dev-plugin-logs-list");
  if (!list) return;
  list.replaceChildren();
  const rows = Array.isArray(entries) ? entries : [];
  if (!rows.length) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = "No worker console or stderr messages captured yet.";
    list.appendChild(empty);
    return;
  }
  for (const entry of rows) {
    const row = document.createElement("div");
    row.className = `dev-plugin-log-row level-${entry.level || "log"}`;
    const meta = document.createElement("span");
    meta.className = "dev-plugin-log-meta";
    meta.textContent = `[${entry.level || "log"}] ${entry.plugin_id || "plugin"}`;
    const msg = document.createElement("span");
    msg.className = "dev-plugin-log-msg";
    // Always use textContent — worker logs are hostile untrusted text.
    msg.textContent = typeof entry.message === "string" ? entry.message : "";
    row.append(meta, msg);
    list.appendChild(row);
  }
}

function renderDevPluginPanel() {
  const panel = $("dev-plugins-panel");
  if (!panel) return;
  const enabledInput = $("dev-plugin-enabled");
  const body = $("dev-plugin-body");
  const folderInput = $("dev-plugin-folder");
  const reloadBtn = $("dev-plugin-reload");
  const removeBtn = $("dev-plugin-remove");
  const statusEl = $("dev-plugin-status");
  const errorEl = $("dev-plugin-error");
  const activeBadge = $("dev-plugin-active-badge");

  if (enabledInput) enabledInput.checked = devPluginState.enabled;
  if (body) body.hidden = !devPluginState.enabled;
  if (folderInput) folderInput.value = devPluginState.folder || "";
  if (reloadBtn) reloadBtn.disabled = !devPluginState.enabled || !devPluginState.folder;
  if (removeBtn) removeBtn.disabled = !devPluginState.folder && !devPluginState.active;
  if (statusEl) statusEl.textContent = devPluginStatusSummary(devPluginState);
  if (errorEl) {
    errorEl.textContent = devPluginState.error || "";
    errorEl.hidden = !devPluginState.error;
  }
  if (activeBadge) {
    activeBadge.hidden = !(devPluginState.enabled && devPluginState.active && devPluginState.active.unreviewed_local);
  }
  renderDevPluginApprovalPanel(devPluginState);
  renderDevPluginGithub(devPluginState);
  renderDevPluginLogs(devPluginLogs);
}

function devPluginEl(tag, className, text) {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}

function devPluginButton(label, className, onClick, disabled = false) {
  const button = devPluginEl("button", className, label);
  button.type = "button";
  button.disabled = disabled;
  button.addEventListener("click", onClick);
  return button;
}

function shortSha(sha) {
  return typeof sha === "string" ? sha.slice(0, 7) : "";
}

function listOrNone(values) {
  return Array.isArray(values) && values.length ? values.join(", ") : "none";
}

function githubApprovalKind(approval) {
  if (approval.is_update) return { title: "Update", action: "Apply update" };
  if (approval.is_reapproval) return { title: "Re-approve", action: "Approve" };
  return { title: "Install", action: "Approve & install" };
}

function githubApprovalSource(approval) {
  const kind = approval.is_release_tag
    ? `Release ${approval.installed_ref}`
    : `Unreleased commit on branch ${approval.installed_ref} (not a tagged release)`;
  const sha = shortSha(approval.commit_sha);
  const commit = approval.is_update && approval.from_sha
    ? `Commit ${shortSha(approval.from_sha)} → ${sha}`
    : `Commit ${sha}`;
  return `${kind} · ${commit}`;
}

function githubApprovalItems(approval) {
  const snap = approval.snapshot || {};
  const diff = approval.diff || {};
  const items = [
    `Plugin ID: ${approval.producer_id} (game: ${snap.game_name || snap.game_key || "unknown"})`,
    `Version: ${approval.version}`,
    `Executables: ${listOrNone(snap.executable_names)}`,
    `Telemetry source: ${devTelemetryDetails(snap)}`,
    `Remote image origins: ${listOrNone(snap.remote_image_origins)}`,
    `Recording mode: ${snap.recording_mode || "replays_only"}`,
  ];
  if (snap.match_recording) items.push(MATCH_RECORDING_PERMISSION);
  if (approval.is_update || (approval.is_reapproval && !diff.is_initial_grant)) {
    items.push(...devPermissionChangeItems(diff, "New since your last approval — "));
  }
  return items;
}

function renderGithubApprovalCard(approval) {
  const kind = githubApprovalKind(approval);
  const card = devPluginEl("div", "dev-plugin-approval dev-plugin-github-card");
  card.dataset.candidateId = String(approval.candidate_id);
  const list = devPluginEl("ul", "dev-plugin-approval-list");
  for (const text of githubApprovalItems(approval)) list.appendChild(devPluginEl("li", "", text));
  const warning = devPluginEl("p", "dev-plugin-approval-warning", DEV_PLUGIN_EXTRA_EXE_WARNING);
  warning.hidden = !(approval.diff && approval.diff.extra_exe_attribution_warning);
  const actions = devPluginEl("div", "dev-plugin-approval-actions");
  actions.append(
    devPluginButton(kind.action, "primary", () => {
      runDevPluginCommand("approve_github_plugin", { candidateId: approval.candidate_id });
    }),
    devPluginButton("Cancel", "", () => {
      runDevPluginCommand("dismiss_github_plugin_approval", { candidateId: approval.candidate_id });
    }),
  );
  card.append(
    devPluginEl("strong", "", `${kind.title} ${approval.full_name}`),
    devPluginEl("span", "dev-plugin-github-meta", githubApprovalSource(approval)),
    list,
    warning,
    actions,
  );
  return card;
}

function githubInstalledNotice(row) {
  switch (row.status) {
    case "shadowed":
      return `Shadowed by your local plugin ${row.shadowed_by || ""}; it will not run until that plugin is removed.`;
    case "tampered_or_error":
      return `Not loaded: ${row.error || "the installed files failed verification"}. Remove it and install it again.`;
    case "conflict":
      return `Not active: ${row.error || "it conflicts with another plugin"}.`;
    case "pending_approval":
      return row.pending_candidate_id
        ? "Waiting for your approval above."
        : "Approval dismissed. Click Check update, or toggle Developer Mode off and on, to review it again.";
    default:
      return row.pending_candidate_id ? "An update is ready to review above." : "";
  }
}

async function checkGithubPluginUpdate(row) {
  if (devGithubRequest) return;
  await runGithubRequest({ kind: "check", producerId: row.producer_id }, async () => {
    const result = await invoke("check_update_github_plugin", { producerId: row.producer_id });
    if (result.up_to_date) devGithubUpToDate[row.producer_id] = result.to_sha;
    else delete devGithubUpToDate[row.producer_id];
    applyDevPluginState(result.state);
  });
}

function renderGithubInstalledRow(row) {
  const el = devPluginEl("div", "dev-plugin-github-row");
  el.dataset.producerId = row.producer_id;
  const head = devPluginEl("div", "dev-plugin-github-row-head");
  head.append(
    devPluginEl("strong", "", row.game_name),
    devPluginEl("code", "dev-plugin-github-id", row.producer_id),
    devPluginEl("span", "dev-plugin-github-meta", `v${row.version}`),
    devPluginEl("span", "unreviewed-local-badge", "Unreviewed"),
  );
  const notice = devPluginEl("p", "dev-plugin-github-notice", githubInstalledNotice(row));
  notice.dataset.status = row.status;
  notice.hidden = !notice.textContent;
  const upToDate = devPluginEl("p", "dev-plugin-github-meta", `Up to date (${shortSha(row.commit_sha)})`);
  upToDate.hidden = devGithubUpToDate[row.producer_id] !== row.commit_sha;
  const checking = devGithubRequest && devGithubRequest.producerId === row.producer_id;
  const actions = devPluginEl("div", "dev-plugin-approval-actions");
  actions.append(
    devPluginButton(checking ? "Checking..." : "Check update", "", () => checkGithubPluginUpdate(row), Boolean(devGithubRequest)),
    devPluginButton("Remove", "danger-text", () => {
      runDevPluginCommand("remove_github_plugin", { producerId: row.producer_id });
    }),
  );
  const telemetry = row.telemetry_source ? ` · ${devTelemetryDetails(row)}` : "";
  el.append(
    head,
    devPluginEl("div", "dev-plugin-github-meta", `${row.full_name} @ ${row.installed_ref} (${shortSha(row.commit_sha)})${telemetry}`),
    notice,
    upToDate,
    actions,
  );
  return el;
}

function renderDevPluginGithub(state = devPluginState) {
  const approvals = state.enabled ? state.pending_github_approvals : [];
  const installed = state.enabled ? state.installed_github_plugins : [];
  const approvalsEl = $("dev-plugin-github-approvals");
  if (approvalsEl) {
    approvalsEl.replaceChildren(...approvals.map(renderGithubApprovalCard));
    approvalsEl.hidden = !approvals.length;
  }
  const installedEl = $("dev-plugin-github-installed");
  const installedList = $("dev-plugin-github-installed-list");
  if (installedList) installedList.replaceChildren(...installed.map(renderGithubInstalledRow));
  if (installedEl) installedEl.hidden = !installed.length;

  const feedbackEl = $("dev-plugin-github-feedback");
  if (feedbackEl) {
    const loading = devGithubRequest
      ? (devGithubRequest.kind === "install"
        ? "Downloading and checking the plugin..."
        : "Checking GitHub for updates...")
      : "";
    feedbackEl.dataset.state = loading ? "loading" : "error";
    feedbackEl.textContent = loading || devGithubError || "";
    feedbackEl.hidden = !feedbackEl.textContent;
  }
  const installBtn = $("dev-plugin-github-install");
  if (installBtn) installBtn.disabled = Boolean(devGithubRequest);
}

async function runGithubRequest(request, run) {
  devGithubRequest = request;
  devGithubError = null;
  renderDevPluginGithub();
  try {
    await run();
  } catch (err) {
    devGithubError = devPluginErrorText(err);
  } finally {
    devGithubRequest = null;
    renderDevPluginGithub();
  }
}

async function installGithubPlugin() {
  if (devGithubRequest) return;
  const urlInput = $("dev-plugin-github-url");
  const url = urlInput ? urlInput.value.trim() : "";
  if (!url) {
    devGithubError = "Enter a GitHub repository URL such as https://github.com/owner/repo";
    renderDevPluginGithub();
    return;
  }
  await runGithubRequest({ kind: "install" }, async () => {
    applyDevPluginState(await invoke("stage_github_plugin", { url }));
    if (urlInput) urlInput.value = "";
  });
}

async function refreshDevPluginState() {
  try {
    const state = await invoke("get_dev_plugin_state");
    applyDevPluginState(state);
    if (state && state.enabled) {
      await refreshDevPluginLogs();
    }
  } catch (err) {
    console.warn("get_dev_plugin_state failed:", err);
  }
}

async function refreshDevPluginLogs() {
  try {
    const res = await invoke("get_dev_plugin_logs");
    devPluginLogs = res && Array.isArray(res.entries) ? res.entries : [];
    renderDevPluginLogs(devPluginLogs);
  } catch (err) {
    console.warn("get_dev_plugin_logs failed:", err);
  }
}

function devPluginErrorText(err) {
  return typeof err === "string" ? err : (err && err.message) || String(err);
}

// A GitHub install, removal, or local-folder removal can change the backend-owned
// `games.plugins.<id>` entry. Adopt that entry into every settings snapshot so the
// Supported Games list never shows (or saves back) a stale enabled state. When
// `enabledOnly` is true (local-folder removal clearing `enabled` on a matching
// GitHub plugin), patch only `enabled` so unsaved review/config edits survive.
async function adoptBackendGamePluginSetting(pluginId, enabledOnly = false) {
  let saved = null;
  try {
    saved = await invoke("get_settings");
  } catch (_) {
    return;
  }
  const entry = saved && saved.games && saved.games.plugins ? saved.games.plugins[pluginId] : undefined;
  const patch = (snapshot) => {
    if (!snapshot) return snapshot;
    const plugins = { ...((snapshot.games && snapshot.games.plugins) || {}) };
    if (entry) {
      plugins[pluginId] = enabledOnly && plugins[pluginId]
        ? { ...plugins[pluginId], enabled: Boolean(entry.enabled) }
        : entry;
    } else if (!enabledOnly) {
      delete plugins[pluginId];
    }
    return { ...snapshot, games: { ...snapshot.games, plugins } };
  };
  currentSettings = patch(currentSettings);
  settingsDraft = patch(settingsDraft);
  settingsIndicatorBaseline = patch(settingsIndicatorBaseline);
  if (entry) {
    gamePluginSettings[pluginId] = enabledOnly && gamePluginSettings[pluginId]
      ? { ...gamePluginSettings[pluginId], enabled: Boolean(entry.enabled) }
      : normalizeGamePluginSettings(entry);
  } else if (!enabledOnly) {
    delete gamePluginSettings[pluginId];
  }
}

async function runDevPluginCommand(cmd, args) {
  const errorEl = $("dev-plugin-error");
  try {
    const next = await invoke(cmd, args);
    if (next && typeof next === "object") {
      applyDevPluginState(next);
    }
    if (typeof invoke === "function") {
      try {
        const changedPluginId = next && typeof next.updated_plugin_settings_id === "string" && next.updated_plugin_settings_id
          ? next.updated_plugin_settings_id
          : null;
        if (changedPluginId) {
          await adoptBackendGamePluginSetting(changedPluginId, cmd === "remove_dev_plugin");
        }
        const plugins = await invoke("list_game_plugins");
        if (Array.isArray(plugins) && typeof syncGamePluginCatalog === "function") {
          syncGamePluginCatalog(plugins);
        }
      } catch (_) {}
    }
  } catch (err) {
    const msg = devPluginErrorText(err);
    if (errorEl) {
      errorEl.textContent = msg;
      errorEl.hidden = false;
    }
  }
}

function bindDevPluginControls() {
  const enabledInput = $("dev-plugin-enabled");
  if (enabledInput && !enabledInput.dataset.bound) {
    enabledInput.dataset.bound = "1";
    enabledInput.addEventListener("change", () => {
      runDevPluginCommand("set_dev_mode_enabled", { enabled: enabledInput.checked });
    });
  }

  const browseBtn = $("dev-plugin-browse");
  if (browseBtn && !browseBtn.dataset.bound) {
    browseBtn.dataset.bound = "1";
    browseBtn.addEventListener("click", async () => {
      try {
        const picked = await invoke("browse_dev_plugin_folder");
        if (typeof picked === "string" && picked.trim()) {
          await runDevPluginCommand("load_dev_plugin_folder", { folder: picked.trim() });
        }
      } catch (err) {
        const errorEl = $("dev-plugin-error");
        if (errorEl) {
          errorEl.textContent = typeof err === "string" ? err : String(err);
          errorEl.hidden = false;
        }
      }
    });
  }

  const githubInstallBtn = $("dev-plugin-github-install");
  if (githubInstallBtn && !githubInstallBtn.dataset.bound) {
    githubInstallBtn.dataset.bound = "1";
    githubInstallBtn.addEventListener("click", installGithubPlugin);
  }

  const githubUrlInput = $("dev-plugin-github-url");
  if (githubUrlInput && !githubUrlInput.dataset.bound) {
    githubUrlInput.dataset.bound = "1";
    githubUrlInput.addEventListener("keydown", (event) => {
      if (event && event.key === "Enter") installGithubPlugin();
    });
  }

  const reloadBtn = $("dev-plugin-reload");
  if (reloadBtn && !reloadBtn.dataset.bound) {
    reloadBtn.dataset.bound = "1";
    reloadBtn.addEventListener("click", () => {
      runDevPluginCommand("reload_dev_plugin");
    });
  }

  const removeBtn = $("dev-plugin-remove");
  if (removeBtn && !removeBtn.dataset.bound) {
    removeBtn.dataset.bound = "1";
    removeBtn.addEventListener("click", () => {
      runDevPluginCommand("remove_dev_plugin");
    });
  }

  const approveBtn = $("dev-plugin-approve");
  if (approveBtn && !approveBtn.dataset.bound) {
    approveBtn.dataset.bound = "1";
    approveBtn.addEventListener("click", () => {
      const candidateId = Number(approveBtn.dataset.candidateId);
      if (Number.isFinite(candidateId) && candidateId > 0) {
        runDevPluginCommand("approve_dev_plugin_permissions", { candidateId });
      }
    });
  }

  const dismissBtn = $("dev-plugin-dismiss");
  if (dismissBtn && !dismissBtn.dataset.bound) {
    dismissBtn.dataset.bound = "1";
    dismissBtn.addEventListener("click", () => {
      runDevPluginCommand("dismiss_dev_plugin_approval");
    });
  }

  const logsRefreshBtn = $("dev-plugin-logs-refresh");
  if (logsRefreshBtn && !logsRefreshBtn.dataset.bound) {
    logsRefreshBtn.dataset.bound = "1";
    logsRefreshBtn.addEventListener("click", () => {
      refreshDevPluginLogs();
    });
  }

  const logsClearBtn = $("dev-plugin-logs-clear");
  if (logsClearBtn && !logsClearBtn.dataset.bound) {
    logsClearBtn.dataset.bound = "1";
    logsClearBtn.addEventListener("click", async () => {
      try {
        await invoke("clear_dev_plugin_logs");
        devPluginLogs = [];
        renderDevPluginLogs(devPluginLogs);
      } catch (err) {
        console.warn("clear_dev_plugin_logs failed:", err);
      }
    });
  }
}
