// Settings: declarative game plugin tabs, controls, and scoped host workflows.
function updateGamePluginSummary(plugin) {
  const summary = document.querySelector(`[data-game-plugin-summary="${plugin.id}"]`);
  if (summary) summary.textContent = gamePluginSummary(plugin);
  const noticeProvider = plugin && plugin.presentation && plugin.presentation.row_notice_provider;
  if (noticeProvider && Object.prototype.hasOwnProperty.call(HOST_ROW_NOTICE_PROVIDERS, noticeProvider)) {
    const noticeText = HOST_ROW_NOTICE_PROVIDERS[noticeProvider](plugin) || "";
    const noticeEl = document.querySelector(`[data-game-plugin-notice="${plugin.id}"]`);
    if (noticeEl) {
      noticeEl.textContent = noticeText;
      noticeEl.hidden = !noticeText;
    }
  }
}

function renderGamePluginModeControl(plugin, settings) {
  if (plugin.replays_only) {
    // No Full session choice: the profile cannot tell matches from menus.
    const fixed = document.createElement("div");
    fixed.className = "segmented-control game-profile-mode game-profile-mode-fixed";
    fixed.setAttribute("aria-label", `${plugin.name} recording mode`);
    const text = document.createElement("span");
    text.textContent = "Replays only";
    text.title = `${plugin.name} supports replay clips only.`;
    fixed.appendChild(text);
    return fixed;
  }
  const control = document.createElement("div");
  control.className = "segmented-control game-profile-mode";
  control.setAttribute("role", "radiogroup");
  control.setAttribute("aria-label", `${plugin.name} recording mode`);
  [
    ["replays_only", "Replays only"],
    ["full_session", "Full session"],
  ].forEach(([value, label]) => {
    const option = document.createElement("label");
    const input = document.createElement("input");
    input.type = "radio";
    input.name = `game-plugin-mode-${plugin.id}`;
    input.value = value;
    input.checked = settings.recording_mode === value;
    input.addEventListener("change", () => {
      if (input.checked) {
        gamePluginSettings[plugin.id] = normalizeGamePluginSettings({
          ...gamePluginSetting(plugin),
          recording_mode: value,
        }, plugin);
        updateGamePluginSummary(plugin);
        updateGameDetectionStatus();
        syncGamePluginSettingsDraft();
      }
    });
    const text = document.createElement("span");
    text.textContent = label;
    option.append(input, text);
    control.appendChild(option);
  });
  return control;
}

function defaultGeneralSettingsTab(plugin) {
  const name = plugin && plugin.name ? plugin.name : "Game";
  return {
    id: "general",
    label: "General",
    controls: [
      {
        type: "toggle",
        id: "review_master",
        binding: "review.enabled",
        label: `Show ${name} match details`,
        variant: "master_card",
      },
    ],
  };
}

function gamePluginSettingsTabDescriptors(plugin) {
  if (!plugin) return [defaultGeneralSettingsTab(null)];
  const declared = plugin.presentation && Array.isArray(plugin.presentation.settings_tabs)
    ? plugin.presentation.settings_tabs.filter((t) => t && typeof t.id === "string" && t.id.trim())
    : [];
  const hasGeneral = declared.some((t) => t.id === "general");
  return hasGeneral ? declared : [defaultGeneralSettingsTab(plugin), ...declared];
}

function gamePluginSettingsTabs(plugin) {
  return gamePluginSettingsTabDescriptors(plugin).map((tab) => tab.id);
}

function syncGamePluginReviewControls(plugin) {
  const settings = gamePluginSetting(plugin);
  const reviewEnabled = settings.review.enabled;
  const master = document.querySelector(`[data-game-plugin-review-enabled="${plugin.id}"]`);
  if (master) master.checked = reviewEnabled;
  const groups = document.querySelectorAll(`[data-game-plugin-review-group="${plugin.id}"]`);
  groups.forEach((group) => {
    const groupName = group.dataset.reviewGroup;
    const groupEnabled = Boolean(settings.review[groupName] && settings.review[groupName].enabled);
    group.classList.toggle("disabled", !reviewEnabled || !groupEnabled);
    group.querySelectorAll("input").forEach((input) => {
      if (input.dataset.reviewKey === "enabled") {
        input.disabled = !reviewEnabled;
      } else {
        input.disabled = !reviewEnabled || !groupEnabled;
      }
    });
  });
}

function updateGamePluginReviewSetting(plugin) {
  const existing = gamePluginSetting(plugin);
  gamePluginSettings[plugin.id] = normalizeGamePluginSettings({
    ...existing,
    review: readGamePluginReviewSettings(plugin, existing.review),
  }, plugin);
  syncGamePluginReviewControls(plugin);
  syncGamePluginSettingsDraft();
  refreshReviewForSettingsChange();
}

function readPluginConfigValue(plugin, key, defaultValue) {
  const settings = gamePluginSetting(plugin);
  const cfg = settings.config && typeof settings.config === "object" ? settings.config : {};
  return Object.prototype.hasOwnProperty.call(cfg, key) ? cfg[key] : defaultValue;
}

function writePluginConfigValue(plugin, key, value) {
  const existing = gamePluginSetting(plugin);
  const nextConfig = {
    ...(existing.config && typeof existing.config === "object" ? existing.config : {}),
    [key]: value,
  };
  gamePluginSettings[plugin.id] = normalizeGamePluginSettings({
    ...existing,
    config: nextConfig,
  }, plugin);
  syncGamePluginSettingsDraft();
  refreshReviewForSettingsChange();
}

function renderGamePluginSettingsButton(plugin) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "game-profile-settings";
  button.dataset.gamePluginSettings = plugin.id;
  button.textContent = "Settings";
  button.setAttribute("aria-label", `${plugin.name} settings`);
  button.addEventListener("click", () => showGamePluginSettingsDialog(plugin));
  return button;
}

// --- Scoped host workflows & live status providers -------------------------

function osuApiConnectionLabel(status = osuApiSettings()) {
  const name = status.username || status.last_connected_username;
  if (status.configured) return name ? `Connected as ${name}` : "Connected";
  if (status.secret_present) return "Saved; test the connection";
  if (status.client_id || status.user || status.credential_target) return "Client secret needed";
  return "Not configured";
}

var osuStatusGeneration = 0;

function updateOsuApiSettingsFromStatus(status) {
  osuStatusGeneration += 1;
  const next = {
    ...osuApiSettings(),
    client_id: status.client_id || null,
    user: status.user || null,
    credential_target: status.credential_target || null,
    last_connected_username: status.username || null,
  };
  if (currentSettings) currentSettings.osu = next;
  if (settingsDraft) settingsDraft.osu = { ...next };
  if (settingsIndicatorBaseline) settingsIndicatorBaseline = { ...settingsIndicatorBaseline, osu: next };
}

function osuApiRequestFromInputs(clientIdInput, clientSecretInput, userInput) {
  return {
    client_id: clientIdInput.value.trim(),
    client_secret: clientSecretInput.value.trim() || null,
    user: userInput.value.trim(),
  };
}

function syncOsuApiInputsFromStatus(clientIdInput, clientSecretInput, userInput, status) {
  if (clientIdInput && status.client_id) clientIdInput.value = status.client_id;
  if (userInput && status.user) userInput.value = status.user;
  if (clientSecretInput) {
    clientSecretInput.value = "";
    clientSecretInput.placeholder = status.secret_present
      ? "Leave blank to keep saved secret"
      : "Paste client secret";
  }
}

async function saveOsuApiSettingsFromInputs(clientIdInput, clientSecretInput, userInput, status) {
  osuStatusGeneration += 1;
  status.textContent = "Saving...";
  const result = await invoke("save_osu_api_settings", {
    request: osuApiRequestFromInputs(clientIdInput, clientSecretInput, userInput),
  });
  updateOsuApiSettingsFromStatus(result);
  syncOsuApiInputsFromStatus(clientIdInput, clientSecretInput, userInput, result);
  status.textContent = osuApiConnectionLabel(result);
  syncSettingsDraftFromForm();
  return result;
}

async function refreshOsuApiStatus(status) {
  const generation = ++osuStatusGeneration;
  const work = captureForegroundWork();
  if (!work) return;
  try {
    const result = await invoke("osu_api_status");
    if (generation !== osuStatusGeneration || !isForegroundWorkCurrent(work)) return;
    updateOsuApiSettingsFromStatus(result);
    status.textContent = osuApiConnectionLabel(result);
  } catch (e) {
    if (generation !== osuStatusGeneration || !isForegroundWorkCurrent(work)) return;
    status.textContent = String(e);
  }
}

// CS2 Game State Integration two-phase setup workflow.
// Install is two-phase: a read-only plan, an explicit in-app confirmation
// showing the exact cfg path, then install(confirmed). Cancel writes nothing.

let cs2GsiNotice = "";

function cs2GsiStatusText(status) {
  if (!status || status.port == null) return "Not set up.";
  if (status.cfg_status === "drifted") {
    return "The config file was changed outside Clipline. Install it again to repair it.";
  }
  if (status.cfg_status === "current") {
    return `Installed at ${status.cfg_path}. Clipline listens on 127.0.0.1:${status.port}.`;
  }
  return "Not installed.";
}

function confirmCs2GsiInstall(plan) {
  const dlg = $("cs2-gsi-confirm-dialog");
  if (dlg.open) return Promise.resolve(false);
  return new Promise((resolve) => {
    $("cs2-gsi-confirm-path").textContent = plan.cfg_path;
    $("cs2-gsi-confirm-replace").hidden = plan.existing === "none";
    $("cs2-gsi-confirm-replace").textContent = plan.existing === "ours"
      ? "This replaces the config Clipline installed earlier."
      : "A file with this name already exists and will be replaced.";
    const finish = (ok) => {
      dlg.removeEventListener("close", onClose);
      if (dlg.open) dlg.close();
      resolve(ok);
    };
    const onClose = () => {
      if (!dlg.open) finish(false);
    };
    dlg.addEventListener("close", onClose);
    $("cs2-gsi-confirm-cancel").onclick = () => finish(false);
    $("cs2-gsi-confirm-accept").onclick = () => finish(true);
    dlg.showModal();
  });
}

async function runCs2GsiInstall(folder) {
  const plan = await invoke("cs2_gsi_plan_install", { folder: folder || null });
  const confirmed = await confirmCs2GsiInstall(plan);
  const result = await invoke("cs2_gsi_install", {
    cfgPath: plan.cfg_path,
    expectedSha256: plan.expected_sha256,
    confirmed,
  });
  if (!confirmed) return false;
  if (result.installed) {
    cs2GsiNotice = result.restart_cs2
      ? "Installed. Restart Counter-Strike 2 so it loads the new config."
      : "Installed. Counter-Strike 2 will send game events next time it starts.";
  }
  return Boolean(result.installed);
}

async function promptCs2GsiOnEnable(plugin) {
  try {
    clearError();
    const status = await invoke("cs2_gsi_status");
    if (status && status.cfg_status === "current" && !status.port_in_use) {
      return;
    }
    if (
      status
      && !status.port_in_use
      && Array.isArray(status.detected_cfg_dirs)
      && status.detected_cfg_dirs.length
    ) {
      const installed = await runCs2GsiInstall(null);
      if (installed) {
        updateGamePluginSummary(plugin);
        if (gamePluginSettingsDialogPluginId === plugin.id && gamePluginSettingsDialogTab === "cs2_gsi") {
          renderGamePluginSettingsDialog();
        }
      }
      return;
    }
    showGamePluginSettingsDialog(plugin, "cs2_gsi");
  } catch (e) {
    setError(String(e));
  }
}

async function runCs2GsiAction(plugin, tabId, action) {
  try {
    clearError();
    await action();
  } catch (e) {
    setError(String(e));
  }
  if (plugin) updateGamePluginSummary(plugin);
  if (
    gamePluginSettingsDialogPluginId === (plugin && plugin.id)
    && (!tabId || gamePluginSettingsDialogTab === tabId)
  ) {
    renderGamePluginSettingsDialog();
  }
}

const HOST_ROW_NOTICE_PROVIDERS = {
  cs2_gsi_status: () => cs2GsiNotice,
};

const HOST_STATUS_PROVIDERS = {
  osu_api_status: (_plugin, ctx) => {
    const statusEl = ctx.formStatusEl;
    if (!statusEl) return;
    statusEl.textContent = osuApiConnectionLabel(osuApiSettings());
    refreshOsuApiStatus(statusEl);
  },
  cs2_gsi_status: (_plugin, ctx) => {
    const info = ctx.statusInfo;
    if (!info) return;
    info.statusLine.textContent = "Checking...";
    info.noticeLine.hidden = !cs2GsiNotice;
    info.noticeLine.textContent = cs2GsiNotice;
    invoke("cs2_gsi_status").then((status) => {
      info.statusLine.textContent = cs2GsiStatusText(status);
      const detectedDirs = Array.isArray(status.detected_cs2_dirs)
        ? status.detected_cs2_dirs
        : [];
      info.detectedLine.hidden = false;
      info.detectedLine.replaceChildren(document.createTextNode("Detected CS2 folder location: "));
      if (detectedDirs.length) {
        detectedDirs.forEach((dir, idx) => {
          if (idx > 0) info.detectedLine.appendChild(document.createTextNode(", "));
          const code = document.createElement("code");
          code.textContent = dir;
          info.detectedLine.appendChild(code);
        });
      } else {
        info.detectedLine.appendChild(
          document.createTextNode("Not found automatically — choose your CS2 folder below."),
        );
      }
      if (status.port_in_use) {
        info.conflictLine.hidden = false;
        info.conflictLine.textContent = `Port ${status.port} is used by another app.`;
      } else {
        info.conflictLine.hidden = true;
        info.conflictLine.textContent = "";
      }
      ctx.applyStatus({
        port_in_use: Boolean(status.port_in_use),
        has_detected_cfg_dirs: Boolean(Array.isArray(status.detected_cfg_dirs) && status.detected_cfg_dirs.length),
        has_cfg_path: Boolean(status.cfg_path),
        cfg_current: status.cfg_status === "current",
        cfg_drifted: status.cfg_status === "drifted",
      });
    }).catch((e) => {
      info.statusLine.textContent = `Could not read CS2 setup: ${e}`;
    });
  },
};

const HOST_SETTINGS_WORKFLOWS = {
  osu_open_setup_guide: async () => {
    try {
      await invoke("open_osu_api_setup_guide");
    } catch (e) {
      setError(String(e));
    }
  },
  osu_account_save: async (_plugin, ctx) => {
    const { inputs, statusEl, setBusy } = ctx.formCtx;
    clearError();
    setBusy(true);
    try {
      await saveOsuApiSettingsFromInputs(
        inputs["osu.client_id"],
        inputs["osu.client_secret"],
        inputs["osu.user"],
        statusEl,
      );
    } catch (e) {
      statusEl.textContent = String(e);
    } finally {
      setBusy(false);
    }
  },
  osu_account_save_and_test: async (_plugin, ctx) => {
    const { inputs, statusEl, setBusy } = ctx.formCtx;
    clearError();
    setBusy(true);
    try {
      await saveOsuApiSettingsFromInputs(
        inputs["osu.client_id"],
        inputs["osu.client_secret"],
        inputs["osu.user"],
        statusEl,
      );
      statusEl.textContent = "Testing...";
      const result = await invoke("test_osu_api_connection");
      updateOsuApiSettingsFromStatus(result.status);
      syncOsuApiInputsFromStatus(
        inputs["osu.client_id"],
        inputs["osu.client_secret"],
        inputs["osu.user"],
        result.status,
      );
      const missing = result.pagination_ceiling_reached ? "; some plays may be missing" : "";
      statusEl.textContent = `Connected. Recent scores: ${result.score_count}, failed: ${result.failed_count}${missing}`;
      await refresh();
    } catch (e) {
      statusEl.textContent = String(e);
    } finally {
      setBusy(false);
    }
  },
  cs2_gsi_install: (plugin, ctx) => runCs2GsiAction(plugin, ctx && ctx.tabId, () => runCs2GsiInstall(null)),
  cs2_gsi_browse_folder: (plugin, ctx) => runCs2GsiAction(plugin, ctx && ctx.tabId, async () => {
    const folder = await invoke("cs2_gsi_browse_folder");
    if (folder) await runCs2GsiInstall(folder);
  }),
  cs2_gsi_rebind: (plugin, ctx) => runCs2GsiAction(plugin, ctx && ctx.tabId, async () => {
    const result = await invoke("cs2_gsi_rebind");
    cs2GsiNotice = result.installed && result.restart_cs2
      ? `Now using port ${result.port}. Restart Counter-Strike 2 so it loads the new config.`
      : `Now using port ${result.port}.`;
  }),
  cs2_gsi_remove: (plugin, ctx) => runCs2GsiAction(plugin, ctx && ctx.tabId, async () => {
    await invoke("cs2_gsi_remove_cfg");
    cs2GsiNotice = "Config removed.";
  }),
  cs2_gsi_prompt_on_enable: (plugin) => promptCs2GsiOnEnable(plugin),
};

// --- Declarative control renderer ------------------------------------------

function evaluateSettingsPredicate(predicate, flags) {
  if (!predicate || predicate === "always") return true;
  if (!flags || typeof flags !== "object") return false;
  if (predicate.startsWith("!")) {
    return !flags[predicate.slice(1)];
  }
  return Boolean(flags[predicate]);
}

function resolveSettingsControlLabel(control, flags) {
  const labelWhen = control && control.label_when && typeof control.label_when === "object"
    ? control.label_when
    : null;
  if (labelWhen && flags) {
    for (const [pred, text] of Object.entries(labelWhen)) {
      if (evaluateSettingsPredicate(pred, flags)) return text;
    }
  }
  return control.label || "";
}

function parseReviewBinding(binding) {
  if (typeof binding !== "string") return null;
  if (binding === "review.enabled") return { master: true };
  const parts = binding.split(".");
  if (parts.length === 3 && parts[0] === "review") {
    return { master: false, group: parts[1], key: parts[2] };
  }
  return null;
}

function renderBoundCheckbox(plugin, binding, labelText, settings) {
  const label = document.createElement("label");
  label.className = "check-line";
  const input = document.createElement("input");
  input.type = "checkbox";
  const reviewBind = parseReviewBinding(binding);
  if (reviewBind && !reviewBind.master) {
    const review = normalizeGamePluginReviewSettings(settings.review);
    const groupSettings = review[reviewBind.group] || {};
    input.checked = Boolean(groupSettings[reviewBind.key]);
    input.dataset.gamePluginReviewSetting = plugin.id;
    input.dataset.reviewGroup = reviewBind.group;
    input.dataset.reviewKey = reviewBind.key;
    input.addEventListener("change", () => updateGamePluginReviewSetting(plugin));
  } else if (typeof binding === "string" && binding.startsWith("league.")) {
    const key = binding.slice("league.".length);
    input.checked = leagueModeSettings?.[key] ?? defaultLeagueModeSettings()[key] ?? false;
    input.dataset.leagueModeRecord = key;
    input.addEventListener("change", updateLeagueModeSetting);
  } else if (typeof binding === "string" && binding.startsWith("config.")) {
    const key = binding.slice("config.".length);
    input.checked = Boolean(readPluginConfigValue(plugin, key, false));
    input.dataset.gamePluginConfigKey = key;
    input.addEventListener("change", () => writePluginConfigValue(plugin, key, input.checked));
  }
  const text = document.createElement("span");
  text.textContent = labelText || "";
  label.append(input, text);
  return label;
}

function renderDeclarativeToggle(plugin, control, settings) {
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  const binding = control.binding || "";
  const reviewBind = parseReviewBinding(binding);
  const label = document.createElement("label");
  label.className = control.variant === "master_card"
    ? "check-line game-review-master-card game-review-master"
    : "check-line";
  const input = document.createElement("input");
  input.type = "checkbox";
  if (reviewBind && reviewBind.master) {
    const review = normalizeGamePluginReviewSettings(settings.review);
    input.checked = review.enabled;
    input.dataset.gamePluginReviewEnabled = plugin.id;
    input.addEventListener("change", () => updateGamePluginReviewSetting(plugin));
  } else if (binding.startsWith("config.")) {
    const key = binding.slice("config.".length);
    input.checked = Boolean(readPluginConfigValue(plugin, key, Boolean(control.default_value)));
    input.dataset.gamePluginConfigKey = key;
    input.addEventListener("change", () => writePluginConfigValue(plugin, key, input.checked));
  }
  const text = document.createElement("span");
  text.textContent = control.label || "";
  label.append(input, text);
  section.appendChild(label);
  if (control.description) {
    const hint = document.createElement("span");
    hint.className = "hint";
    hint.textContent = control.description;
    section.appendChild(hint);
  }
  return section;
}

function renderDeclarativeCheckboxGroup(plugin, control, settings) {
  const sections = Array.isArray(control.sections) ? control.sections : [];
  const reviewMaster = parseReviewBinding(control.binding);

  if (sections.length) {
    const section = document.createElement("section");
    section.className = "game-review-group";
    if (reviewMaster && !reviewMaster.master) {
      section.dataset.gamePluginReviewGroup = plugin.id;
      section.dataset.reviewGroup = reviewMaster.group;
      const review = normalizeGamePluginReviewSettings(settings.review);
      const groupSettings = review[reviewMaster.group] || {};
      const head = document.createElement("label");
      head.className = "check-line game-review-master-card game-review-group-head";
      const enabled = document.createElement("input");
      enabled.type = "checkbox";
      enabled.checked = Boolean(groupSettings[reviewMaster.key]);
      enabled.dataset.gamePluginReviewSetting = plugin.id;
      enabled.dataset.reviewGroup = reviewMaster.group;
      enabled.dataset.reviewKey = reviewMaster.key;
      enabled.addEventListener("change", () => updateGamePluginReviewSetting(plugin));
      const title = document.createElement("strong");
      title.textContent = control.label || "";
      head.append(enabled, title);
      section.appendChild(head);
    } else if (control.label) {
      const title = document.createElement("strong");
      title.textContent = control.label;
      section.appendChild(title);
    }

    const groups = document.createElement("div");
    groups.className = "game-review-option-groups";
    for (const optionGroup of sections) {
      const groupEl = document.createElement("section");
      groupEl.className = "game-review-option-group";
      const title = document.createElement("strong");
      title.textContent = optionGroup.label || "";
      const list = document.createElement("div");
      list.className = "game-review-option-list";
      for (const item of optionGroup.items || []) {
        list.appendChild(renderBoundCheckbox(plugin, item.binding, item.label, settings));
      }
      groupEl.append(title, list);
      groups.appendChild(groupEl);
    }
    section.appendChild(groups);
    return section;
  }

  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  if (control.label) {
    const title = document.createElement("strong");
    title.textContent = control.label;
    section.appendChild(title);
  }
  if (control.description) {
    const hint = document.createElement("span");
    hint.className = "hint";
    hint.textContent = control.description;
    section.appendChild(hint);
  }
  for (const item of Array.isArray(control.items) ? control.items : []) {
    if (item && typeof item === "object" && item.binding) {
      section.appendChild(renderBoundCheckbox(plugin, item.binding, item.label, settings));
    }
  }
  if (hasLeagueComboInputs(control)) {
    section.append(
      leagueComboChoices("Display corner", "combo_corner", [
        ["top_left", "Top left"], ["top_right", "Top right"],
        ["bottom_left", "Bottom left"], ["bottom_right", "Bottom right"],
      ], "Applies to playback and clips exported with Burn in combo."),
      leagueComboChoices("Background analysis", "combo_decoders", [
        [1, "Low · 1"], [2, "Balanced · 2"], [3, "Fast · 3"], [4, "Max · 4"],
      ], "More parallel decoders use more CPU. Analysis pauses during games and full-session recording."),
      renderLeagueComboOverrides(),
    );
  }
  return section;
}

function hasLeagueComboInputs(control) {
  return Array.isArray(control?.items) && control.items.some((item) => item?.binding === "league.record_combo_inputs");
}

function leagueComboChoices(title, key, options, description) {
  const group = document.createElement("fieldset");
  group.className = "league-combo-choices " + key;
  const legend = document.createElement("legend");
  legend.textContent = title;
  const controls = document.createElement("div");
  const hint = document.createElement("div");
  hint.className = "hint";
  hint.textContent = description;
  hint.id = "league-" + key + "-hint";
  group.setAttribute("aria-describedby", hint.id);
  const selected = leagueModeSettings?.[key] ?? defaultLeagueModeSettings()[key];
  for (const [value, text] of options) {
    const label = document.createElement("label");
    const input = document.createElement("input");
    input.type = "radio";
    input.name = "league-" + key;
    input.value = String(value);
    input.checked = selected === value;
    if (key === "combo_corner") input.dataset.comboCorner = String(value);
    else input.dataset.comboDecoders = String(value);
    input.addEventListener("change", () => {
      if (!input.checked) return;
      leagueModeSettings = { ...leagueModeSettings, [key]: value };
      syncSettingsDraftFromForm();
    });
    const caption = document.createElement("span");
    caption.textContent = text;
    label.append(input, caption);
    controls.appendChild(label);
  }
  group.append(legend, controls, hint);
  return group;
}

function renderLeagueComboOverrides() {
  const actions = [
    ["q", "Q"], ["w", "W"], ["e", "E"], ["r", "R"], ["d", "D"], ["f", "F"],
    ["item1", "Item 1"], ["item2", "Item 2"], ["item3", "Item 3"], ["vision", "Trinket"],
    ["item4", "Item 4"], ["item5", "Item 5"], ["item6", "Item 6"],
  ];
  const details = document.createElement("details");
  details.className = "league-overrides";
  const summary = document.createElement("summary");
  const hint = document.createElement("div");
  hint.className = "hint";
  hint.textContent = "Leave blank for automatic bindings. To override for all champions, enter one or two "
    + "shortcuts separated by a comma (e.g. Shift+Q, Ctrl+M4). Use M1–M5 for mouse buttons.";
  const head = document.createElement("div");
  head.className = "league-overrides-head";
  const source = document.createElement("span");
  source.className = "hint";
  source.setAttribute("role", "status");
  const clearAll = connectorButton("Clear all", () => {
    for (const row of rows) row.input.value = "";
    update();
  });
  head.append(source, clearAll);
  details.append(summary, hint, head);

  const rows = actions.map(([id, label]) => {
    const row = document.createElement("div");
    row.className = "league-override-row";
    const name = document.createElement("label");
    name.textContent = label;
    const detected = document.createElement("span");
    detected.className = "hint";
    const input = document.createElement("input");
    input.type = "text";
    input.id = "league-combo-" + id;
    name.htmlFor = input.id;
    detected.id = input.id + "-detected";
    input.dataset.leagueComboOverride = id;
    input.placeholder = "Automatic";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.value = leagueModeSettings?.combo_overrides?.[id] || "";
    input.addEventListener("input", update);
    input.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" || event.isComposing) return;
      event.preventDefault?.();
      input.blur?.();
    });
    const off = connectorButton("Off", () => {
      input.value = "off";
      update();
    });
    off.setAttribute("aria-label", "Turn off " + label);
    const clear = connectorButton("Clear", () => {
      input.value = "";
      update();
    });
    clear.setAttribute("aria-label", "Use automatic bindings for " + label);
    const error = document.createElement("span");
    error.className = "league-override-error";
    error.id = input.id + "-error";
    input.setAttribute("aria-describedby", detected.id + " " + error.id);
    row.append(name, detected, input, off, clear, error);
    details.appendChild(row);
    return { id, input, off, clear, detected, error };
  });

  function refreshRows(overrides) {
    const errors = leagueComboOverrideErrors(overrides);
    const count = Object.keys(overrides).length;
    summary.textContent = count ? `Overrides (${count})` : "Overrides";
    if (Object.keys(errors).length) summary.textContent += " · Check shortcuts";
    clearAll.disabled = !count;
    for (const { id, input, off, clear, error } of rows) {
      clear.disabled = !overrides[id];
      off.disabled = overrides[id]?.toLowerCase() === "off";
      error.textContent = errors[id] || "";
      input.setAttribute("aria-invalid", String(Boolean(errors[id])));
    }
  }

  function update() {
    // Replace the map so the saved settings and dirty baseline keep their own values.
    const overrides = {};
    for (const { id, input } of rows) {
      const value = input.value.trim();
      if (value) overrides[id] = value;
    }
    leagueModeSettings = { ...leagueModeSettings, combo_overrides: overrides };
    refreshRows(overrides);
    syncSettingsDraftFromForm();
  }

  refreshRows(leagueModeSettings?.combo_overrides || {});
  let generation = 0;
  details.addEventListener("toggle", async () => {
    const request = ++generation;
    if (!details.open) return;
    source.textContent = "Checking automatic bindings…";
    for (const row of rows) row.detected.textContent = "";
    try {
      const preview = await invoke("league_combo_bindings");
      if (request !== generation || !details.open) return;
      if (!preview?.bindings) throw new Error("Missing bindings");
      source.textContent = `Automatic · ${preview.source} (before champion changes)`;
      for (const { id, detected } of rows) {
        const binding = preview.bindings[id];
        detected.textContent = binding === "" ? "Unbound" : binding ?? "—";
      }
    } catch {
      if (request === generation) source.textContent = "Automatic preview unavailable. Reopen to retry.";
    }
  });
  return details;
}

function renderDeclarativeSelect(plugin, control) {
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  const label = document.createElement("label");
  label.className = "osu-api-field";
  const labelSpan = document.createElement("span");
  labelSpan.textContent = control.label || "";
  const select = document.createElement("select");
  const key = typeof control.binding === "string" && control.binding.startsWith("config.")
    ? control.binding.slice("config.".length)
    : "";
  const current = key
    ? readPluginConfigValue(plugin, key, control.default_value != null ? String(control.default_value) : "")
    : "";
  for (const opt of Array.isArray(control.options) ? control.options : []) {
    const option = document.createElement("option");
    option.value = opt.value;
    option.textContent = opt.label;
    if (String(current) === String(opt.value)) option.selected = true;
    select.appendChild(option);
  }
  if (key) {
    select.dataset.gamePluginConfigKey = key;
    select.addEventListener("change", () => writePluginConfigValue(plugin, key, select.value));
  }
  label.append(labelSpan, select);
  section.appendChild(label);
  return section;
}

function renderDeclarativeInput(plugin, control, formCtx) {
  const label = document.createElement("label");
  label.className = "osu-api-field";
  const labelSpan = document.createElement("span");
  labelSpan.textContent = control.label || "";
  const input = document.createElement("input");
  input.type = control.type === "secret" ? "password" : "text";
  if (control.input_mode) input.inputMode = control.input_mode;
  if (control.autocomplete) input.autocomplete = control.autocomplete;
  const binding = control.binding || "";
  if (binding.startsWith("osu.")) {
    const osu = osuApiSettings();
    const fieldKey = binding.slice("osu.".length);
    if (control.type === "secret") {
      input.placeholder = osu.credential_target && control.placeholder_when_set
        ? control.placeholder_when_set
        : (control.placeholder || "");
    } else {
      input.placeholder = control.placeholder || "";
      input.value = osu[fieldKey] || "";
    }
  } else if (binding.startsWith("config.")) {
    const key = binding.slice("config.".length);
    input.placeholder = control.placeholder || "";
    const stored = readPluginConfigValue(plugin, key, control.default_value != null ? String(control.default_value) : "");
    input.value = stored == null ? "" : String(stored);
    input.dataset.gamePluginConfigKey = key;
    input.addEventListener("input", () => writePluginConfigValue(plugin, key, input.value));
  }
  if (formCtx && binding) {
    formCtx.inputs[binding] = input;
  }
  label.append(labelSpan, input);
  if (formCtx) return label;
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  section.appendChild(label);
  return section;
}

function renderDeclarativeInfoList(control, statusCtx) {
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  if (control.label) {
    const title = document.createElement("strong");
    title.textContent = control.label;
    section.appendChild(title);
  }
  if (control.description) {
    const hint = document.createElement(statusCtx && statusCtx.hasProvider ? "p" : "span");
    hint.className = "hint";
    hint.textContent = control.description;
    section.appendChild(hint);
  }
  if (Array.isArray(control.items) && control.items.length) {
    const list = document.createElement("div");
    list.className = "osu-play-settings-list";
    for (const entry of control.items) {
      if (typeof entry !== "string") continue;
      const item = document.createElement("div");
      item.textContent = entry;
      list.appendChild(item);
    }
    section.appendChild(list);
  }
  if (statusCtx && statusCtx.hasProvider && !statusCtx.statusInfo) {
    const statusLine = document.createElement("p");
    statusLine.className = "cs2-gsi-status";
    statusLine.textContent = "Checking...";
    const detectedLine = document.createElement("p");
    detectedLine.className = "cs2-gsi-detected";
    detectedLine.hidden = true;
    const noticeLine = document.createElement("p");
    noticeLine.className = "cs2-gsi-notice";
    noticeLine.hidden = true;
    const conflictLine = document.createElement("p");
    conflictLine.className = "cs2-gsi-conflict";
    conflictLine.hidden = true;
    const actionsEl = document.createElement("div");
    actionsEl.className = "cs2-gsi-actions";
    actionsEl.hidden = true;
    section.append(statusLine, detectedLine, noticeLine, conflictLine, actionsEl);
    statusCtx.statusInfo = { statusLine, detectedLine, noticeLine, conflictLine, actionsEl };
  }
  return section;
}

function renderDeclarativeWorkflowButton(plugin, control, ctx) {
  const button = document.createElement("button");
  button.type = "button";
  if (control.variant === "icon_help") {
    button.className = "osu-guide-button";
  } else if (control.primary) {
    button.className = "primary";
  }
  button.textContent = control.label || "";
  if (control.aria_label) {
    button.title = control.aria_label;
    button.setAttribute("aria-label", control.aria_label);
  }
  if (control.id) button.dataset.workflowControlId = control.id;
  if (control.visible_when) button.hidden = true;
  button.addEventListener("click", () => {
    const handler = HOST_SETTINGS_WORKFLOWS[control.workflow_action];
    if (typeof handler === "function") handler(plugin, ctx);
  });
  return button;
}

function renderDeclarativeFormGroup(plugin, control, statusCtx) {
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  const heading = document.createElement("div");
  heading.className = "osu-api-heading";
  const title = document.createElement("strong");
  title.textContent = control.label || "";
  heading.appendChild(title);

  const fields = document.createElement("div");
  fields.className = "osu-api-fields";
  const actions = document.createElement("div");
  actions.className = "osu-account-actions";
  const statusEl = document.createElement("span");
  statusEl.className = "hint";

  const formCtx = {
    inputs: {},
    actionButtons: [],
    statusEl,
    setBusy: (busy) => {
      for (const btn of formCtx.actionButtons) btn.disabled = Boolean(busy);
    },
  };
  const workflowCtx = { formCtx, statusCtx };

  for (const child of Array.isArray(control.controls) ? control.controls : []) {
    if (child.type === "workflow_action" && child.variant === "icon_help") {
      heading.appendChild(renderDeclarativeWorkflowButton(plugin, child, workflowCtx));
    } else if (child.type === "text" || child.type === "secret") {
      fields.appendChild(renderDeclarativeInput(plugin, child, formCtx));
    } else if (child.type === "workflow_action") {
      const btn = renderDeclarativeWorkflowButton(plugin, child, workflowCtx);
      formCtx.actionButtons.push(btn);
      actions.appendChild(btn);
    }
  }
  actions.appendChild(statusEl);
  if (statusCtx) statusCtx.formStatusEl = statusEl;

  section.appendChild(heading);
  if (control.description) {
    const hint = document.createElement("span");
    hint.className = "hint";
    hint.textContent = control.description;
    section.appendChild(hint);
  }
  section.append(fields, actions);
  return section;
}

function renderDeclarativeHelpLink(control) {
  const safeUrl = PlayerCore.safeExternalHttpsUrl(control.href);
  if (!safeUrl) return null;
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  const button = document.createElement("button");
  button.type = "button";
  button.className = "plugin-external-link";
  button.textContent = control.label || "Open help";
  button.title = safeUrl;
  button.addEventListener("click", () => {
    invoke("open_plugin_external_url", { url: safeUrl }).catch((e) => {
      setError(String(e));
    });
  });
  section.appendChild(button);
  return section;
}

function connectorButton(label, action) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  button.addEventListener("click", action);
  return button;
}

function renderPluginConnectionTab(plugin) {
  const root = document.createElement("div");
  root.className = "game-plugin-settings-panel";
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  const status = document.createElement("p");
  const endpoint = document.createElement("code");
  const token = document.createElement("p");
  const hint = document.createElement("p");
  const feedback = document.createElement("p");
  feedback.setAttribute("role", "status");
  const args = { producerId: plugin.id };
  let busy = false;
  function show(connection) {
    status.textContent = connection.listening
      ? "Listening on 127.0.0.1:" + connection.port
      : connection.diagnostic || "Not running";
    endpoint.textContent = connection.endpoint || "";
    copyUrl.disabled = !connection.endpoint;
    token.textContent = connection.has_token ? "Token ••••••••••••••••" : "Token not generated";
    hint.textContent = connection.setup_hint || "";
    hint.hidden = !connection.setup_hint;
  }
  async function run(action) {
    if (busy) return;
    busy = true;
    feedback.textContent = "";
    try {
      await action();
    } catch (error) {
      feedback.textContent = String(error);
    } finally {
      busy = false;
    }
  }
  const copyUrl = connectorButton("Copy URL", () => run(async () => {
    await invoke("copy_text_to_clipboard", { text: endpoint.textContent });
    feedback.textContent = "URL copied";
  }));
  copyUrl.disabled = true;
  const copyToken = connectorButton("Copy token", () => run(async () => {
    await invoke("plugin_connection_copy_token", args);
    show(await invoke("plugin_connection_status", args));
    feedback.textContent = "Token copied";
  }));
  const rotateToken = connectorButton("Rotate token", () => run(async () => {
    show(await invoke("plugin_connection_rotate_token", args));
    feedback.textContent = "Token rotated. Update the game or mod configuration.";
  }));
  const port = document.createElement("input");
  port.type = "text";
  port.inputMode = "numeric";
  port.placeholder = "Automatic";
  port.setAttribute("aria-label", "New port, blank for automatic");
  const rebind = () => run(async () => {
    const value = port.value.trim();
    if (value && (!/^\d+$/.test(value) || Number(value) < 1 || Number(value) > 65535)) {
      feedback.textContent = "Enter a port from 1 to 65535, or leave it blank.";
      return;
    }
    show(await invoke("plugin_connection_rebind", { ...args, port: value ? Number(value) : null }));
    port.value = "";
    feedback.textContent = "Shared port updated";
  });
  port.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      rebind();
    }
  });
  section.append(status, endpoint, token, hint, copyUrl, copyToken, rotateToken,
    port, connectorButton("Use a different port", rebind), feedback);
  root.appendChild(section);
  run(async () => show(await invoke("plugin_connection_status", args)));
  return root;
}

function renderPluginLogSourceTab(plugin) {
  const root = document.createElement("div");
  root.className = "game-plugin-settings-panel";
  const section = document.createElement("section");
  section.className = "game-plugin-settings-section";
  const confirmed = document.createElement("p");
  const hint = document.createElement("p");
  const detected = document.createElement("div");
  const diagnostic = document.createElement("p");
  const feedback = document.createElement("p");
  feedback.setAttribute("role", "status");
  const args = { producerId: plugin.id };
  let busy = false;
  function show(source) {
    confirmed.textContent = source.confirmed_path || "Not configured";
    clear.disabled = !source.confirmed_path;
    hint.textContent = source.setup_hint || "";
    hint.hidden = !source.setup_hint;
    diagnostic.textContent = source.diagnostic || "";
    diagnostic.hidden = !source.diagnostic;
    detected.replaceChildren();
    for (const candidate of source.candidates || []) {
      const path = typeof candidate === "string" ? candidate : candidate.path;
      const scope = typeof candidate === "string" ? null : candidate.scope;
      const row = document.createElement("div");
      const name = document.createElement("code");
      name.textContent = scope ? `${path} (${scope})` : path;
      row.append(name, connectorButton("Use detected log", () => run(
        "plugin_log_source_confirm", { ...args, path },
      )));
      detected.appendChild(row);
    }
  }
  async function run(command, payload = args) {
    if (busy) return;
    busy = true;
    feedback.textContent = "";
    try {
      const response = await invoke(command, payload);
      if (response) show(response);
    } catch (error) {
      feedback.textContent = String(error);
    } finally {
      busy = false;
    }
  }
  const browse = document.createElement("details");
  const summary = document.createElement("summary");
  summary.textContent = "Choose log file or folder...";
  browse.append(summary,
    connectorButton("Choose file...", () => run("plugin_log_source_browse", { ...args, folder: false })),
    connectorButton("Choose folder...", () => run("plugin_log_source_browse", { ...args, folder: true })),
  );
  const clear = connectorButton("Clear", () => run("plugin_log_source_clear"));
  clear.disabled = true;
  section.append(confirmed, hint, diagnostic, detected, browse, clear, feedback);
  root.appendChild(section);
  run("plugin_log_source_status");
  return root;
}

function renderDeclarativeSettingsTab(plugin, tabDescriptor, settings) {
  if (tabDescriptor.id === "plugin_connection") return renderPluginConnectionTab(plugin);
  if (tabDescriptor.id === "plugin_log_source") return renderPluginLogSourceTab(plugin);
  const root = document.createElement("div");
  const hasFormGroup = Array.isArray(tabDescriptor.controls)
    && tabDescriptor.controls.some((c) => c && c.type === "form_group");
  root.className = hasFormGroup
    ? "game-plugin-settings-panel osu-account-panel"
    : "game-plugin-settings-panel";

  if (tabDescriptor.id === "general") {
    const modeSection = document.createElement("section");
    modeSection.className = "game-plugin-settings-section";
    const modeTitle = document.createElement("strong");
    modeTitle.textContent = "Recording";
    modeSection.append(modeTitle, renderGamePluginModeControl(plugin, settings));
    root.appendChild(modeSection);
  }

  const reactiveControls = [];
  const statusCtx = {
    hasProvider: Boolean(tabDescriptor.status_provider),
    statusInfo: null,
    formStatusEl: null,
    applyStatus: (flags) => {
      for (const entry of reactiveControls) {
        entry.button.hidden = !evaluateSettingsPredicate(entry.control.visible_when, flags);
        entry.button.textContent = resolveSettingsControlLabel(entry.control, flags);
      }
      if (statusCtx.statusInfo && statusCtx.statusInfo.actionsEl) {
        statusCtx.statusInfo.actionsEl.hidden = false;
      }
    },
  };

  for (const control of Array.isArray(tabDescriptor.controls) ? tabDescriptor.controls : []) {
    if (!control || typeof control !== "object") continue;
    if (control.type === "toggle") {
      root.appendChild(renderDeclarativeToggle(plugin, control, settings));
    } else if (control.type === "checkbox_group") {
      root.appendChild(renderDeclarativeCheckboxGroup(plugin, control, settings));
    } else if (control.type === "select") {
      root.appendChild(renderDeclarativeSelect(plugin, control));
    } else if (control.type === "text" || control.type === "secret") {
      root.appendChild(renderDeclarativeInput(plugin, control, null));
    } else if (control.type === "info_list") {
      root.appendChild(renderDeclarativeInfoList(control, statusCtx));
    } else if (control.type === "form_group") {
      root.appendChild(renderDeclarativeFormGroup(plugin, control, statusCtx));
    } else if (control.type === "workflow_action") {
      const btn = renderDeclarativeWorkflowButton(plugin, control, { statusCtx, tabId: tabDescriptor.id });
      reactiveControls.push({ control, button: btn });
      if (statusCtx.statusInfo && statusCtx.statusInfo.actionsEl) {
        statusCtx.statusInfo.actionsEl.appendChild(btn);
      } else {
        root.appendChild(btn);
      }
    } else if (control.type === "help_link") {
      const link = renderDeclarativeHelpLink(control);
      if (link) root.appendChild(link);
    }
  }

  if (
    tabDescriptor.status_provider
    && Object.prototype.hasOwnProperty.call(HOST_STATUS_PROVIDERS, tabDescriptor.status_provider)
  ) {
    HOST_STATUS_PROVIDERS[tabDescriptor.status_provider](plugin, statusCtx);
  }
  return root;
}

function renderGamePluginSettingsDialog(plugin = gamePluginSettingsDialogPlugin()) {
  if (!plugin) return;
  const settings = gamePluginSetting(plugin);
  const tabDescriptors = gamePluginSettingsTabDescriptors(plugin);
  const availableTabs = tabDescriptors.map((t) => t.id);
  const tabId = availableTabs.includes(gamePluginSettingsDialogTab)
    ? gamePluginSettingsDialogTab
    : availableTabs[0];
  gamePluginSettingsDialogTab = tabId;
  gamePluginSettings[plugin.id] = settings;

  $("game-plugin-settings-title").textContent = `${plugin.name} settings`;
  $("game-plugin-settings-subtitle").textContent = "";
  const unreviewedBadge = $("game-plugin-settings-unreviewed-badge");
  if (unreviewedBadge) {
    unreviewedBadge.hidden = !plugin.unreviewed_local;
  }

  const tabsNav = $("game-plugin-settings-tabs");
  if (tabsNav) {
    tabsNav.replaceChildren();
    for (const descriptor of tabDescriptors) {
      const button = document.createElement("button");
      button.type = "button";
      const active = descriptor.id === tabId;
      button.className = active ? "tab active" : "tab";
      button.setAttribute("role", "tab");
      button.setAttribute("aria-selected", String(active));
      button.dataset.gamePluginSettingsTab = descriptor.id;
      button.tabIndex = active ? 0 : -1;
      button.textContent = descriptor.label || descriptor.id;
      button.addEventListener("click", () => setGamePluginSettingsTab(descriptor.id));
      tabsNav.appendChild(button);
    }
  }

  const activeDescriptor = tabDescriptors.find((t) => t.id === tabId) || tabDescriptors[0];
  const body = $("game-plugin-settings-body");
  body.replaceChildren(renderDeclarativeSettingsTab(plugin, activeDescriptor, settings));
  syncGamePluginReviewControls(plugin);
}

function showGamePluginSettingsDialog(plugin, tab = "general") {
  gamePluginSettingsDialogPluginId = plugin.id;
  const availableTabs = gamePluginSettingsTabs(plugin);
  gamePluginSettingsDialogTab = availableTabs.includes(tab) ? tab : availableTabs[0];
  renderGamePluginSettingsDialog(plugin);
  const dialog = $("game-plugin-settings-dialog");
  if (!dialog.open) dialog.showModal();
}

function hideGamePluginSettingsDialog() {
  const dialog = $("game-plugin-settings-dialog");
  if (dialog.open) dialog.close();
  else gamePluginSettingsDialogPluginId = null;
}

function setGamePluginSettingsTab(tab) {
  const plugin = gamePluginSettingsDialogPlugin();
  if (!gamePluginSettingsTabs(plugin).includes(tab)) return;
  syncGamePluginSettingsDraft();
  gamePluginSettingsDialogTab = tab;
  renderGamePluginSettingsDialog();
}

function ensureGamePluginDefaults() {
  for (const plugin of gamePlugins) {
    gamePluginSettings[plugin.id] = gamePluginSetting(plugin);
  }
}

function settingsWithGamePluginDefaults(settings) {
  if (!settings) return settings;
  const existing = settings.games?.plugins || {};
  const missing = gamePlugins.filter((plugin) => !Object.hasOwn(existing, plugin.id));
  if (!missing.length) return settings;
  const plugins = { ...existing };
  for (const plugin of missing) plugins[plugin.id] = defaultGamePluginSettings(plugin);
  return { ...settings, games: { ...settings.games, plugins } };
}

var gamePluginCatalogSnapshot = "";

function syncGamePluginCatalog(nextPlugins) {
  const plugins = Array.isArray(nextPlugins) ? nextPlugins : [];
  const snapshot = JSON.stringify(stableSettingsSnapshot(
    plugins.map((plugin) => [plugin, gamePluginSetting(plugin)]),
  ));
  const changed = snapshot !== gamePluginCatalogSnapshot;
  if (changed) {
    gamePluginCatalogSnapshot = snapshot;
    gamePlugins = plugins;
    ensureGamePluginDefaults();
    currentSettings = settingsWithGamePluginDefaults(currentSettings);
    settingsDraft = settingsWithGamePluginDefaults(settingsDraft);
    settingsIndicatorBaseline = settingsWithGamePluginDefaults(settingsIndicatorBaseline);
    renderGamePlugins();
    if (typeof syncGallerySearchFacets === "function") syncGallerySearchFacets();
    if (gamePluginSettingsDialogPluginId && !gamePluginSettingsDialogPlugin()) {
      hideGamePluginSettingsDialog();
    } else if (gamePluginSettingsDialogPluginId) {
      renderGamePluginSettingsDialog();
    }
  }
  updateGameDetectionStatus();
  if (changed) {
    for (const clip of clipsCache) {
      if (clip && clip._pluginDetailLoaded) {
        clip._pluginDetailLoaded = false;
      }
    }
    if (typeof cachedReviewTimelineData !== "undefined") {
      cachedReviewTimelineData = null;
    }
  }
  if (changed && clipsCache.length) renderClips();
  if (changed && currentClip) {
    currentClip._pluginDetailLoaded = false;
    renderReviewSideRail(currentClip);
    renderGameMetadataPanel(currentClip);
    if (typeof renderMarkers === "function") renderMarkers();
  }
}

function renderGamePlugins() {
  if (!settingsOpen) return;
  const root = $("supported-games");
  root.replaceChildren();
  if (!gamePlugins.length) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = "No supported games available";
    root.appendChild(empty);
    syncSettingsChangeIndicators();
    // Removing the last plugin is what orphans its Steam cfg, so the banner must refresh here too.
    refreshOrphanedCs2CfgBanner();
    return;
  }

  for (const plugin of gamePlugins) {
    const settings = gamePluginSetting(plugin);

    const row = document.createElement("div");
    row.className = "game-profile supported";
    row.dataset.gamePluginId = plugin.id;
    row.dataset.settingsKey = `games.plugins.${plugin.id}`;
    if (gamePluginSettingsTabDescriptors(plugin).some((tab) =>
      Array.isArray(tab.controls) && tab.controls.some(hasLeagueComboInputs)
    )) {
      row.dataset.settingsKey += " league.record_combo_inputs league.combo_overrides league.combo_corner league.combo_decoders";
    }

    const enabled = document.createElement("label");
    enabled.className = "check-line";
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.checked = settings.enabled;
    checkbox.dataset.gamePluginEnabled = plugin.id;
    checkbox.addEventListener("change", () => {
      gamePluginSettings[plugin.id] = {
        ...gamePluginSetting(plugin),
        enabled: checkbox.checked,
      };
      updateGamePluginSummary(plugin);
      updateGameDetectionStatus();
      syncGamePluginSettingsDraft();
      const onEnableWorkflow = plugin.presentation && plugin.presentation.on_enable_workflow;
      if (
        checkbox.checked
        && onEnableWorkflow
        && Object.prototype.hasOwnProperty.call(HOST_SETTINGS_WORKFLOWS, onEnableWorkflow)
      ) {
        HOST_SETTINGS_WORKFLOWS[onEnableWorkflow](plugin);
      }
    });
    enabled.appendChild(checkbox);

    const icon = gameIconEl(plugin.icon, plugin.name);

    const meta = document.createElement("div");
    meta.className = "game-profile-meta";
    const nameRow = document.createElement("div");
    nameRow.className = "game-profile-name-row";
    const name = document.createElement("strong");
    name.textContent = plugin.name;
    nameRow.appendChild(name);
    if (plugin.unreviewed_local) {
      const badge = document.createElement("span");
      badge.className = "unreviewed-local-badge";
      badge.dataset.unreviewedLocalBadge = plugin.id;
      badge.textContent = "Unreviewed local plugin";
      nameRow.appendChild(badge);
    }
    const summary = document.createElement("span");
    summary.dataset.gamePluginSummary = plugin.id;
    summary.textContent = gamePluginSummary(plugin, settings);
    meta.append(nameRow, summary);
    const noticeProvider = plugin.presentation && plugin.presentation.row_notice_provider;
    if (noticeProvider && Object.prototype.hasOwnProperty.call(HOST_ROW_NOTICE_PROVIDERS, noticeProvider)) {
      const noticeText = HOST_ROW_NOTICE_PROVIDERS[noticeProvider](plugin) || "";
      const noticeEl = document.createElement("span");
      noticeEl.className = "cs2-gsi-row-notice";
      noticeEl.dataset.gamePluginNotice = plugin.id;
      noticeEl.textContent = noticeText;
      noticeEl.hidden = !noticeText;
      meta.append(noticeEl);
    }

    row.append(
      enabled,
      icon,
      meta,
      renderGamePluginSettingsButton(plugin),
    );
    root.appendChild(row);
  }
  syncSettingsChangeIndicators();
  refreshOrphanedCs2CfgBanner();
}

function hasRegisteredCs2GsiSetupTab() {
  return gamePlugins.some(
    (plugin) =>
      plugin
      && plugin.presentation
      && Array.isArray(plugin.presentation.settings_tabs)
      && plugin.presentation.settings_tabs.some((tab) => tab && tab.id === "cs2_gsi"),
  );
}

function refreshOrphanedCs2CfgBanner() {
  const banner = $("cs2-orphaned-cfg-banner");
  const textEl = $("cs2-orphaned-cfg-text");
  const removeBtn = $("cs2-orphaned-cfg-remove");
  if (!banner || !textEl || !removeBtn) return;
  if (!settingsOpen || hasRegisteredCs2GsiSetupTab()) {
    banner.hidden = true;
    return;
  }
  if (!removeBtn.dataset.bound) {
    removeBtn.dataset.bound = "1";
    removeBtn.addEventListener("click", async () => {
      removeBtn.disabled = true;
      try {
        clearError();
        await invoke("cs2_gsi_remove_cfg");
      } catch (e) {
        setError(String(e));
      } finally {
        removeBtn.disabled = false;
        refreshOrphanedCs2CfgBanner();
      }
    });
  }
  Promise.resolve(invoke("cs2_gsi_status"))
    .then((status) => {
      if (!settingsOpen || hasRegisteredCs2GsiSetupTab()) {
        banner.hidden = true;
        return;
      }
      const cfgPath = status && typeof status.cfg_path === "string" ? status.cfg_path.trim() : "";
      if (!cfgPath) {
        banner.hidden = true;
        return;
      }
      textEl.textContent = `A Clipline CS2 Game State Integration config is still installed at ${cfgPath}.`;
      banner.hidden = false;
    })
    .catch(() => {
      banner.hidden = true;
    });
}
