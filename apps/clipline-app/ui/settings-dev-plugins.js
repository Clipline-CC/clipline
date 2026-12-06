// Settings -> Games: opt-in Developer Mode local plugin management & bounded worker log viewer.
// Kept separate from `settings-game-plugins.js` so generic plugin rendering stays strictly declarative.

var devPluginState = {
  enabled: false,
  folder: null,
  override_bundled_cs2: false,
  status: "disabled",
  active: null,
  pending_approval: null,
  error: null,
};

var devPluginLogs = [];

function applyDevPluginState(next) {
  if (!next || typeof next !== "object") return;
  devPluginState = {
    enabled: Boolean(next.enabled),
    folder: typeof next.folder === "string" && next.folder.trim() ? next.folder : null,
    override_bundled_cs2: Boolean(next.override_bundled_cs2),
    status: typeof next.status === "string" ? next.status : "disabled",
    active: next.active || null,
    pending_approval: next.pending_approval || null,
    error: typeof next.error === "string" && next.error ? next.error : null,
  };
  renderDevPluginPanel();
}

function devPluginStatusSummary(state = devPluginState) {
  if (!state.enabled) return "Developer Mode is off. Only built-in and bundled trackers run.";
  if (state.status === "active" && state.active) {
    return `Active: ${state.active.game_name} (${state.active.producer_id} v${state.active.version}) — Unreviewed local plugin`;
  }
  if (state.status === "pending_approval" && state.pending_approval) {
    const snap = state.pending_approval.snapshot;
    return `Approval required for ${snap.producer_id} before activating local code.`;
  }
  if (state.status === "error") {
    return "Local plugin could not be loaded. Built-in trackers remain active.";
  }
  return "Select a local plugin folder containing clipline-plugin.json and transform.js.";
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
      : `Permissions expanded on reload (${snap.producer_id || "local"})`;
  }

  if (listEl) {
    listEl.replaceChildren();
    const items = [];
    if (diff.is_initial_grant) {
      items.push(`Plugin ID: ${snap.producer_id || "unknown"} (game: ${snap.game_name || snap.game_key || "unknown"})`);
      items.push(`Folder: ${snap.canonical_folder_path || ""}`);
      items.push(`Telemetry source: ${snap.telemetry_source || "none"}`);
      items.push(`Recording mode: ${snap.recording_mode || "replays_only"}`);
      if (snap.override_bundled_cs2) {
        items.push("Overrides bundled CS2 tracker for cs2.exe");
      }
    } else if (diff.identity_or_folder_changed) {
      items.push(`Plugin identity or folder changed (${snap.producer_id || "unknown"})`);
    }
    if (Array.isArray(diff.added_executables) && diff.added_executables.length) {
      items.push(`Executables: ${diff.added_executables.join(", ")}`);
    }
    if (Array.isArray(diff.added_remote_image_origins) && diff.added_remote_image_origins.length) {
      items.push(`Remote image origins: ${diff.added_remote_image_origins.join(", ")}`);
    }
    if (Array.isArray(diff.telemetry_source_changed) && diff.telemetry_source_changed.length === 2) {
      items.push(`Telemetry source changed: ${diff.telemetry_source_changed[0]} -> ${diff.telemetry_source_changed[1]}`);
    }
    if (Array.isArray(diff.recording_mode_changed) && diff.recording_mode_changed.length === 2) {
      items.push(`Recording mode changed: ${diff.recording_mode_changed[0]} -> ${diff.recording_mode_changed[1]}`);
    }
    if (Array.isArray(diff.override_changed) && diff.override_changed.length === 2) {
      items.push(`Override bundled CS2 changed: ${diff.override_changed[0] ? "on" : "off"} -> ${diff.override_changed[1] ? "on" : "off"}`);
    }
    for (const text of items) {
      const li = document.createElement("li");
      li.textContent = text;
      listEl.appendChild(li);
    }
  }

  if (warnEl) {
    const showExtraWarn = Boolean(diff.extra_exe_attribution_warning);
    warnEl.hidden = !showExtraWarn;
    warnEl.textContent = showExtraWarn
      ? "Note: sessions matched on additional executables declared alongside cs2.exe will still be attributed to Counter-Strike 2 in Library and Cloud."
      : "";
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
  const overrideInput = $("dev-plugin-override-cs2");
  const reloadBtn = $("dev-plugin-reload");
  const removeBtn = $("dev-plugin-remove");
  const statusEl = $("dev-plugin-status");
  const errorEl = $("dev-plugin-error");
  const activeBadge = $("dev-plugin-active-badge");

  if (enabledInput) enabledInput.checked = devPluginState.enabled;
  if (body) body.hidden = !devPluginState.enabled;
  if (folderInput) folderInput.value = devPluginState.folder || "";
  if (overrideInput) overrideInput.checked = devPluginState.override_bundled_cs2;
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
  renderDevPluginLogs(devPluginLogs);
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

async function runDevPluginCommand(cmd, args) {
  const errorEl = $("dev-plugin-error");
  try {
    const next = await invoke(cmd, args);
    if (next && typeof next === "object") {
      applyDevPluginState(next);
    }
    if (typeof invoke === "function") {
      try {
        const plugins = await invoke("list_game_plugins");
        if (Array.isArray(plugins) && typeof syncGamePluginCatalog === "function") {
          syncGamePluginCatalog(plugins);
        }
      } catch (_) {}
    }
  } catch (err) {
    const msg = typeof err === "string" ? err : (err && err.message) || String(err);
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

  const overrideInput = $("dev-plugin-override-cs2");
  if (overrideInput && !overrideInput.dataset.bound) {
    overrideInput.dataset.bound = "1";
    overrideInput.addEventListener("change", () => {
      runDevPluginCommand("set_dev_override_bundled_cs2", {
        overrideBundledCs2: overrideInput.checked,
      });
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
