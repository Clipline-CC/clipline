// First-launch setup and Settings replay share the same controller.
var firstRunStep = 0;
var firstRunCandidates = [];
var firstRunSelectedCandidateIds = new Set();
var firstRunRecommendation = null;
var firstRunPauseEdited = false;
var firstRunReplay = false;
var firstRunBusy = false;
var firstRunCloseResolver = null;

function firstRunSelectedText(id) {
  const select = $(id);
  return select.selectedOptions[0] ? select.selectedOptions[0].textContent : "";
}

function firstRunVolumeLabel(value) {
  return `${Math.round(Number(value) * 100)}%`;
}

function syncFirstRunAudioFields() {
  const overlay = $("first-run-setup");
  if (!overlay) return;
  const outputEnabled = $("first-run-output-enabled").checked;
  $("first-run-output-device").disabled = !outputEnabled;
  $("first-run-output-volume").disabled = !outputEnabled || $("first-run-output-device").value === "none";
  const testingHere = micTestRunning && micTestSurface === "first-run";
  $("first-run-mic-device").disabled = testingHere;
  $("first-run-mic-volume").disabled = testingHere;
  $("first-run-mic-mono").disabled = testingHere;
  $("first-run-test-mic").textContent = testingHere ? "Stop testing" : "Test mic";
  $("first-run-output-volume-label").textContent = firstRunVolumeLabel(
    firstRunRange("first-run-output-volume"),
  );
  $("first-run-mic-volume-label").textContent = firstRunVolumeLabel(
    firstRunRange("first-run-mic-volume"),
  );
  syncRangeProgress($("first-run-output-volume"));
  syncRangeProgress($("first-run-mic-volume"));
}

function syncFirstRunRecordingFields() {
  const replay = firstRunRange("first-run-replay");
  const resolution = outputResolutionOption($("first-run-resolution").value);
  const quality = recordingQualityPreset(
    Number($("first-run-quality").value),
    resolution.id,
  );
  const smoothness = smoothnessPreset(Number($("first-run-fps").value));
  const advanced = firstRunAdvancedRecording();
  $("first-run-replay-label").textContent = PlayerCore.replaySizeSummary(
    replay, advanced?.bitrate_mbps ?? quality.bitrate, advanced?.fps ?? smoothness.fps,
    currentSettings?.video_rate_control,
  );
  $("first-run-resolution-label").textContent =
    `${resolution.label} output, ${resolution.hint}.`;
  $("first-run-quality-label").textContent = recordingQualitySummary(quality);
  $("first-run-fps-label").textContent =
    `${smoothness.label} — ${smoothness.hint}.`;
  for (const id of [
    "first-run-replay",
    "first-run-quality",
    "first-run-fps",
  ]) syncRangeProgress($(id));
}

function renderFirstRunAudioDevices(audio = settingsFormSource().audio || defaultAudioSettings()) {
  const output = playbackSourcesFromAudio(audio)[0] || defaultAudioSettings().playback_sources[0];
  const sources = firstRunSavedOutputs();
  const outputSelect = $("first-run-output-device");
  const note = $("first-run-output-note");
  note.hidden = sources.length <= 1;
  note.textContent = "Additional outputs are preserved. Manage them in Settings.";
  fillDeviceSelect(
    "first-run-output-device",
    audioDevices.outputs,
    "Default output device",
    output.device_id === "none" ? null : output.device_id,
    {
      staleLabel: output.label,
      allowDefault: sources.length <= 1,
      usedIds: new Set(sources.slice(1).map(source => source.device_id)),
    },
  );
  if (firstRunReplay && !sources.length) {
    const none = document.createElement("option");
    none.value = "none";
    none.textContent = "No playback devices";
    outputSelect.appendChild(none);
    if (output.device_id === "none" || !audio.playback_sources?.length) outputSelect.value = "none";
  }
  fillDeviceSelect(
    "first-run-mic-device",
    audioDevices.inputs,
    "Default microphone",
    audio.mic_device_id,
  );
  syncFirstRunAudioFields();
}

function renderFirstRunCaptureTargets(desired = firstRunCaptureValue(currentSettings)) {
  const source = $("set-capture");
  const target = $("first-run-capture-target");
  target.replaceChildren();
  if (firstRunCaptureValue(currentSettings) === "saved") {
    const saved = document.createElement("option");
    saved.value = "saved";
    saved.textContent = `Keep current target — ${captureSourceLabel(currentSettings)}`;
    target.appendChild(saved);
  }
  for (const option of source.options) {
    if (option.value === "display_region") continue;
    target.appendChild(option.cloneNode(true));
  }
  if (!target.options.length) {
    const option = document.createElement("option");
    option.value = "primary_monitor";
    option.textContent = "Primary display";
    target.appendChild(option);
  }
  target.value = Array.from(target.options).some((option) => option.value === desired)
    ? desired
    : target.options[0].value;
}

function seedFirstRunFromSettings(settings) {
  const audio = { ...defaultAudioSettings(), ...(settings.audio || {}) };
  const output = playbackSourcesFromAudio(audio)[0] || defaultAudioSettings().playback_sources[0];
  const games = { ...defaultGameSettings(), ...(settings.games || {}) };
  const replay = Math.min(120, Math.max(5, Number(settings.replay_window_s) || 60));
  const resolution = outputResolutionOption(settings.output_resolution).id;
  $("first-run-hotkey").value = settings.hotkey || "F6";
  $("first-run-media-dir").value = settings.media_dir || "";
  $("first-run-quota").value = String(settings.disk_quota_gb ?? 10);
  $("first-run-startup").checked = !!settings.open_on_startup;
  $("first-run-output-enabled").checked = !!audio.output_enabled;
  if (audio.playback_sources.length) $("first-run-output-device").value = output.device_id || "";
  seedFirstRunRange("first-run-output-volume", output.volume ?? 1);
  $("first-run-mic-enabled").checked = !!audio.mic_enabled;
  $("first-run-mic-device").value = audio.mic_device_id || "";
  seedFirstRunRange("first-run-mic-volume", audio.mic_volume ?? 1);
  $("first-run-mic-mono").checked = (audio.mic_channels || "mono") === "mono";
  $("first-run-pause-no-game").checked = games.auto_detect && games.pause_when_no_game;
  seedFirstRunRange("first-run-replay", replay);
  $("first-run-resolution").value = resolution;
  $("first-run-quality").value = String(settings.video_quality
    ? PlayerCore.qualityIndexForId(settings.video_quality)
    : qualityIndexForBitrate(settings.bitrate_mbps, resolution));
  $("first-run-fps").value = String(smoothnessIndexForFps(settings.fps));
  syncFirstRunAudioFields();
  syncFirstRunRecordingFields();
}

function renderFirstRunSupportedGames() {
  const root = $("first-run-supported-games");
  root.replaceChildren();
  const supported = gamePlugins.filter(plugin => !plugin.unreviewed_local);
  if (!supported.length) {
    const empty = document.createElement("div");
    empty.className = "first-run-empty-state";
    empty.textContent = "No built-in game integrations are available.";
    root.appendChild(empty);
    return;
  }
  for (const plugin of supported) {
    const row = document.createElement("label");
    row.className = "first-run-supported-game";
    const icon = gameIconEl(plugin.icon, plugin.name);
    const meta = document.createElement("span");
    const name = document.createElement("strong");
    name.textContent = plugin.name;
    const summary = document.createElement("small");
    summary.textContent = plugin.summary;
    meta.append(name, summary);
    const enabled = document.createElement("input");
    enabled.type = "checkbox";
    enabled.checked = gamePluginSetting(plugin).enabled;
    enabled.dataset.firstRunPlugin = plugin.id;
    enabled.setAttribute("aria-label", `Enable ${plugin.name}`);
    row.append(icon, meta, enabled);
    root.appendChild(row);
  }
}

function renderFirstRunDetectedGames() {
  const root = $("first-run-detected-games");
  const status = $("first-run-game-scan-status");
  root.replaceChildren();
  if (!firstRunCandidates.length) {
    syncFirstRunDetectedCount();
    root.hidden = true;
    $("first-run-detected-actions").hidden = true;
    status.hidden = false;
    status.replaceChildren();
    const title = document.createElement("strong");
    title.textContent = "No new games found";
    const detail = document.createElement("span");
    detail.textContent = "You can run detection again whenever your installed games change.";
    status.append(title, detail);
    return;
  }
  status.hidden = true;
  root.hidden = false;
  $("first-run-detected-actions").hidden = false;
  for (const candidate of firstRunCandidates) {
    const key = detectedGameKey(candidate);
    const row = document.createElement("label");
    row.className = "first-run-detected-game";
    const selected = document.createElement("input");
    selected.type = "checkbox";
    selected.checked = firstRunSelectedCandidateIds.has(key);
    selected.addEventListener("change", () => {
      if (selected.checked) firstRunSelectedCandidateIds.add(key);
      else firstRunSelectedCandidateIds.delete(key);
      syncFirstRunDetectedCount();
    });
    const icon = gameIconEl(candidate.icon, candidate.name);
    const meta = document.createElement("span");
    const name = document.createElement("strong");
    name.textContent = candidate.name || "Detected game";
    const detail = document.createElement("small");
    detail.textContent = detectedGameMeta(candidate);
    meta.append(name, detail);
    row.append(selected, icon, meta);
    root.appendChild(row);
  }
  syncFirstRunDetectedCount();
}

function syncFirstRunDetectedCount() {
  const count = firstRunSelectedCandidateIds.size;
  const selectAll = $("first-run-select-all");
  selectAll.disabled = firstRunCandidates.length === 0;
  selectAll.checked = count > 0 && count === firstRunCandidates.length;
  selectAll.indeterminate = count > 0 && count < firstRunCandidates.length;
  $("first-run-detected-count").textContent = count
    ? `${count} game${count === 1 ? "" : "s"} selected`
    : "No games selected";
}

function resetFirstRunGameDetection() {
  firstRunCandidates = [];
  firstRunSelectedCandidateIds.clear();
  syncFirstRunDetectedCount();
  $("first-run-detected-games").hidden = true;
  $("first-run-detected-actions").hidden = true;
  const status = $("first-run-game-scan-status");
  status.hidden = false;
  status.replaceChildren();
  const title = document.createElement("strong");
  title.textContent = "No scan yet";
  const detail = document.createElement("span");
  detail.textContent = "Run detection to find installed and currently running games.";
  status.append(title, detail);
}

function setFirstRunBusy(busy) {
  firstRunBusy = busy;
  for (const id of ["start-setup", "auto-setup", "detect-games", "back", "next", "cancel", "finish", "browse"]) {
    $("first-run-" + id).disabled = busy;
  }
}

async function detectFirstRunGames(selectAll = false) {
  const scanButton = $("first-run-detect-games");
  const status = $("first-run-game-scan-status");
  scanButton.textContent = "Scanning...";
  firstRunCandidates = [];
  firstRunSelectedCandidateIds.clear();
  syncFirstRunDetectedCount();
  $("first-run-detected-games").hidden = true;
  $("first-run-detected-actions").hidden = true;
  status.hidden = false;
  status.replaceChildren();
  const title = document.createElement("strong");
  title.textContent = "Scanning installed games...";
  const detail = document.createElement("span");
  detail.textContent = "This usually takes a few seconds.";
  status.append(title, detail);
  $("first-run-error").textContent = "";
  try {
    const candidates = await invoke("detect_installed_games", {
      existingCustomGames: customGames,
    });
    firstRunCandidates = Array.isArray(candidates) ? candidates : [];
    if (selectAll) {
      for (const candidate of firstRunCandidates) firstRunSelectedCandidateIds.add(detectedGameKey(candidate));
    }
    renderFirstRunDetectedGames();
    if (firstRunRecommendation) firstRunRecommendation.warning = "";
    return true;
  } catch (error) {
    status.hidden = false;
    status.replaceChildren();
    const title = document.createElement("strong");
    title.textContent = "Game detection did not finish";
    const detail = document.createElement("span");
    detail.textContent = "Try Detect Games again, or continue without detected games.";
    status.append(title, detail);
    $("first-run-error").textContent = String(error);
    if (firstRunRecommendation) {
      firstRunRecommendation.warning =
        "Game detection could not finish. You can go Back and try it again, or continue without detected games.";
    }
    return false;
  } finally {
    scanButton.textContent = "Detect Games";
  }
}

function firstRunDetectedGameAdditions() {
  const selected = firstRunCandidates.filter((candidate) =>
    firstRunSelectedCandidateIds.has(detectedGameKey(candidate)),
  );
  const usedIds = new Set(customGames.map((game) => game.id));
  return selected
    .filter((candidate) =>
      !customGames.some((game) => customGameMatchesCandidate(game, candidate)))
    .map((candidate) => customGameFromDetectedCandidate(candidate, usedIds));
}

async function applyFirstRunRecommendedSetup() {
  const button = $("first-run-auto-setup");
  button.textContent = "Setting up...";
  $("first-run-intro-error").hidden = true;
  firstRunRecommendation = null;
  try {
    await Promise.all([ensureDisplaysLoaded(), ensureAudioDevicesLoaded()]);
    renderFirstRunCaptureTargets();
    renderFirstRunAudioDevices();

    if (!firstRunHotkeyConflict("F6")) $("first-run-hotkey").value = "F6";
    $("first-run-quota").value = "10";
    $("first-run-startup").checked = true;
    const microphoneAvailable = audioDevices.inputs.length > 0;
    if (!firstRunReplay) {
      $("first-run-output-enabled").checked = true;
      $("first-run-output-device").value = "";
      $("first-run-output-volume").value = "1";
      $("first-run-mic-enabled").checked = microphoneAvailable;
      $("first-run-mic-device").value = "";
      $("first-run-mic-volume").value = "1";
      $("first-run-mic-mono").checked = true;
      const primary = primaryDisplay();
      if (primary) $("first-run-capture-target").value = displayCaptureValue(primary);
    }
    $("first-run-pause-no-game").checked = true;
    seedFirstRunRange("first-run-replay", 30);
    $("first-run-resolution").value = "720p";
    $("first-run-quality").value = "1";
    $("first-run-fps").value = "1";
    for (const input of document.querySelectorAll("[data-first-run-plugin]")) {
      input.checked = true;
    }
    syncFirstRunAudioFields();
    syncFirstRunRecordingFields();

    const detected = await detectFirstRunGames(true);
    firstRunRecommendation = {
      warning: detected
        ? ""
        : "Game detection could not finish. You can go Back and try it again, or continue without detected games.",
    };
    showFirstRunStep(3);
  } finally {
    button.textContent = "Set this up for me";
  }
}

function updateFirstRunReview() {
  const quality = recordingQualityPreset(
    Number($("first-run-quality").value),
    outputResolutionOption($("first-run-resolution").value).id,
  );
  const smoothness = smoothnessPreset(Number($("first-run-fps").value));
  const supported = Array.from(
    document.querySelectorAll("[data-first-run-plugin]:checked"),
  ).map((input) => {
    const plugin = gamePlugins.find((item) => item.id === input.dataset.firstRunPlugin);
    return plugin ? plugin.name : input.dataset.firstRunPlugin;
  });
  const stagedGames = firstRunCandidates.filter((candidate) =>
    firstRunSelectedCandidateIds.has(detectedGameKey(candidate)),
  );
  const otherGames = [
    ...customGames.map((game) => game.name),
    ...stagedGames.map((game) => game.name || "Detected game"),
  ];
  $("first-run-summary-hotkey").textContent = $("first-run-hotkey").value;
  $("first-run-summary-folder").textContent = $("first-run-media-dir").value;
  $("first-run-summary-quota").textContent = Number($("first-run-quota").value)
    ? `${$("first-run-quota").value} GB` : "Unlimited";
  $("first-run-summary-startup").textContent = $("first-run-startup").checked ? "On" : "Off";
  $("first-run-summary-output").textContent = firstRunOutputSummary();
  $("first-run-summary-input").textContent = $("first-run-mic-enabled").checked
    ? `${firstRunSelectedText("first-run-mic-device")} at ${firstRunVolumeLabel(firstRunRange("first-run-mic-volume"))}`
    : "Off";
  $("first-run-summary-capture").textContent = firstRunSelectedText("first-run-capture-target");
  const games = firstRunGameOptions();
  $("first-run-summary-pause").textContent = !games.auto_detect || !games.pause_when_no_game ? "Off"
    : games.auto_detect_steam_launches ? "On, ask before adding new Steam games" : "On";
  $("first-run-summary-replay").textContent = settingDurationLabel(firstRunRange("first-run-replay"));
  $("first-run-summary-storage").textContent = firstRunRecommendation
    ? "Memory"
    : $("set-replay-disk-enabled").checked ? "Disk" : "Memory";
  const advanced = firstRunAdvancedRecording();
  $("first-run-summary-resolution").textContent = advanced
    ? `${advanced.output_width} × ${advanced.output_height} (advanced)` : firstRunSelectedText("first-run-resolution");
  $("first-run-summary-quality").textContent = advanced
    ? `${advanced.bitrate_mbps} Mbps` : `${quality.label} (${quality.bitrate} Mbps)`;
  $("first-run-summary-fps").textContent = advanced ? `${advanced.fps} FPS` : smoothness.label;
  $("first-run-summary-supported").textContent = supported.length ? supported.join(", ") : "None";
  $("first-run-summary-other").textContent = otherGames.length
    ? otherGames.join(", ")
    : "None added";

  const autoSummary = $("first-run-auto-summary");
  autoSummary.hidden = !firstRunRecommendation;
  if (firstRunRecommendation) {
    const gameCount = firstRunSelectedCandidateIds.size;
    $("first-run-auto-summary-text").textContent =
      `${$("first-run-summary-resolution").textContent} at ${$("first-run-summary-fps").textContent}, `
      + `${$("first-run-summary-replay").textContent} replays in memory. `
      + `${gameCount} detected game${gameCount === 1 ? "" : "s"} ready to add.`;
    const warning = $("first-run-auto-warning");
    warning.textContent = firstRunRecommendation.warning;
    warning.hidden = !firstRunRecommendation.warning;
  }
}

function showFirstRunError(error) {
  const target = $("first-run-intro").hidden ? $("first-run-error") : $("first-run-intro-error");
  target.textContent = String(error);
  target.hidden = false;
}

async function stopFirstRunMicTest() {
  if (!micTestRunning || micTestSurface !== "first-run") return;
  await stopMicTest();
}

function showFirstRunIntro() {
  const overlay = $("first-run-setup");
  overlay.classList.add("intro");
  $("first-run-intro").hidden = false;
  $("first-run-error").textContent = "";
}

function showFirstRunStep(step) {
  const overlay = $("first-run-setup");
  overlay.classList.remove("intro");
  $("first-run-intro").hidden = true;
  firstRunStep = Math.max(0, Math.min(3, step));
  document.querySelectorAll("[data-first-run-page]").forEach((page) => {
    page.hidden = Number(page.dataset.firstRunPage) !== firstRunStep;
  });
  document.querySelectorAll("[data-first-run-step]").forEach((item) => {
    const itemStep = Number(item.dataset.firstRunStep);
    item.classList.toggle("active", itemStep === firstRunStep);
    item.classList.toggle("complete", itemStep < firstRunStep);
    if (itemStep === firstRunStep) item.setAttribute("aria-current", "step");
    else item.removeAttribute("aria-current");
  });
  $("first-run-back").hidden = firstRunStep === 0;
  $("first-run-next").hidden = firstRunStep === 3;
  $("first-run-finish").hidden = firstRunStep !== 3;
  $("first-run-error").textContent = "";
  if (firstRunStep === 3) updateFirstRunReview();
  $("first-run-content").scrollTop = 0;
}

function closeFirstRunSetup({ discard = false } = {}) {
  const replayed = firstRunReplay;
  const resolveClosed = firstRunCloseResolver;
  firstRunReplay = false;
  firstRunCloseResolver = null;
  firstRunHotkeyCapturing = false;
  $("first-run-hotkey").classList.remove("recording");
  $("first-run-hotkey").blur();
  $("first-run-setup").hidden = true;
  const app = document.querySelector(".app");
  app.inert = false;
  app.removeAttribute("aria-hidden");
  syncHotkeyCapturePause();
  if (replayed) {
    if (discard && currentSettings) fillSettings(currentSettings);
    toggleSettings(true);
  }
  if (resolveClosed) resolveClosed();
}

async function runFirstRunAction(action) {
  if (firstRunBusy || !firstRunCloseResolver) return;
  const session = firstRunCloseResolver;
  setFirstRunBusy(true);
  try {
    await action();
  } catch (error) {
    showFirstRunError(error);
  } finally {
    if (session === firstRunCloseResolver) setFirstRunBusy(false);
  }
}

async function cancelFirstRunSetup() {
  if (!firstRunReplay) return;
  await runFirstRunAction(async () => {
    await stopFirstRunMicTest();
    closeFirstRunSetup({ discard: true });
  });
}

async function finishFirstRunSetup() {
  if (firstRunStep !== 3) return;
  await runFirstRunAction(async () => {
    const finish = $("first-run-finish");
    const shouldStartRecording = !firstRunReplay;
    const error = validateFirstRunBasics();
    if (error) {
      showFirstRunStep(0);
      showFirstRunError(error);
      return;
    }
    finish.textContent = shouldStartRecording ? "Starting..." : "Saving...";
    $("first-run-error").textContent = "";
    try {
      await stopFirstRunMicTest();
      await queueSettingsWrite(async () => {
        const settings = firstRunSettings();
        const saved = await invoke("save_settings", { settings });
        fillSettings(saved);
      });
    } finally {
      finish.textContent = shouldStartRecording ? "Start Clipline" : "Save Settings";
    }
    closeFirstRunSetup();
    if (shouldStartRecording) {
      try {
        recordingRequested = await invoke("set_recording", { recording: true });
      } catch (error) {
        setError(error, { message: "Setup was saved. Clipline couldn’t start recording." });
        return;
      }
      updateCaptureStatus();
      await refresh().catch(error => setError(error));
    }
  });
}

function loadFirstRunDevices() {
  const resolveSetup = firstRunCloseResolver;
  if (!resolveSetup) return;
  Promise.all([ensureDisplaysLoaded(), ensureAudioDevicesLoaded()]).then(([displaysReady, audioReady]) => {
    if (!displaysReady || !audioReady || resolveSetup !== firstRunCloseResolver) return;
    renderFirstRunCaptureTargets($("first-run-capture-target").value);
    const output = $("first-run-output-device").selectedOptions[0];
    renderFirstRunAudioDevices({
      playback_sources: [{ device_id: output?.value, label: output?.dataset.deviceName }],
      mic_device_id: selectedDeviceId("first-run-mic-device"),
    });
    if (firstRunStep === 3 && $("first-run-intro").hidden) updateFirstRunReview();
  }).catch((error) => {
    if (resolveSetup === firstRunCloseResolver) showFirstRunError(error);
  });
}

async function openFirstRunSetup(settings, replay = false) {
  const closed = new Promise((resolve) => {
    firstRunCloseResolver = resolve;
  });
  const finish = $("first-run-finish");
  const autoSetup = $("first-run-auto-setup");
  firstRunReplay = replay;
  firstRunPauseEdited = false;
  finish.disabled = false;
  finish.textContent = replay ? "Save Settings" : "Start Clipline";
  autoSetup.disabled = false;
  autoSetup.textContent = "Set this up for me";
  firstRunRecommendation = null;
  resetFirstRunGameDetection();
  setFirstRunBusy(false);
  $("first-run-intro-error").hidden = true;
  const description = $("first-run-recommendation-description");
  description.dataset.original ??= description.textContent;
  description.textContent = replay
    ? "Find games and apply recommended replay settings. Keep your capture target, audio devices and advanced recording settings."
    : description.dataset.original;
  const advanced = firstRunAdvancedRecording();
  $("first-run-advanced-note").hidden = !advanced;
  $("first-run-advanced-note").textContent = advanced
    ? `Keeping advanced recording at ${advanced.output_width} × ${advanced.output_height}, ${advanced.bitrate_mbps} Mbps and ${advanced.fps} FPS. Change these in Settings.` : "";
  document.querySelectorAll("[data-first-run-basic]").forEach(row => { row.hidden = !!advanced; });
  $("first-run-auto-summary").hidden = true;
  $("first-run-auto-warning").hidden = true;
  $("first-run-back").disabled = false;
  $("first-run-cancel").hidden = !replay;
  const app = document.querySelector(".app");
  app.inert = true;
  app.setAttribute("aria-hidden", "true");
  $("first-run-setup").hidden = false;
  $("first-run-media-dir").value = settings.media_dir || "";
  renderFirstRunSupportedGames();
  renderFirstRunCaptureTargets();
  renderFirstRunAudioDevices(settings.audio || defaultAudioSettings());
  if (replay) seedFirstRunFromSettings(settings);
  else syncFirstRunRecordingFields();
  showFirstRunIntro();
  $("first-run-start-setup").focus();
  loadFirstRunDevices();
  return closed;
}

$("play-first-run-wizard").addEventListener("click", async () => {
  if (!currentSettings) return;
  if (settingsHaveUnsavedChanges()) {
    showSettingsDiscardWarning();
    return;
  }
  toggleSettings(false);
  await openFirstRunSetup(currentSettings, true);
});

$("first-run-browse").addEventListener("click", () => runFirstRunAction(async () => {
  $("first-run-error").textContent = "";
  const selected = await invoke("choose_media_folder");
  if (selected) $("first-run-media-dir").value = selected;
}));

$("first-run-hotkey").addEventListener("focus", () => {
  $("first-run-hotkey").classList.add("recording");
  firstRunHotkeyCapturing = true;
  syncHotkeyCapturePause();
});
$("first-run-hotkey").addEventListener("blur", () => {
  $("first-run-hotkey").classList.remove("recording");
  firstRunHotkeyCapturing = false;
  syncHotkeyCapturePause();
});
$("first-run-hotkey").addEventListener("keydown", (event) => {
  if (event.key === "Tab") return;
  event.preventDefault();
  event.stopPropagation();
  const result = hotkeyFromKeyEvent(event);
  if (result.kind === "captured") {
    $("first-run-hotkey").value = result.value;
    $("first-run-error").textContent = "";
    $("first-run-hotkey").blur();
  } else if (result.kind === "invalid") {
    $("first-run-error").textContent = result.message;
  } else if (result.kind === "cancel") {
    $("first-run-hotkey").blur();
  }
});
$("first-run-hotkey").addEventListener("mousedown", (event) => {
  if (event.button === 0) return;
  event.preventDefault();
  const field = $("first-run-hotkey");
  if (!focusHotkeyRecorder(field)) return;
  const result = hotkeyFromMouseEvent(event);
  if (result.kind === "captured") {
    field.value = result.value;
    $("first-run-error").textContent = "";
    field.blur();
  } else {
    $("first-run-error").textContent = result.message;
  }
});
$("first-run-hotkey").addEventListener("auxclick", (event) => event.preventDefault());
$("first-run-hotkey").addEventListener("paste", (event) => event.preventDefault());

for (const id of ["first-run-output-enabled", "first-run-output-device"]) {
  $(id).addEventListener("change", syncFirstRunAudioFields);
}
for (const id of ["first-run-output-volume", "first-run-mic-volume", "first-run-replay"]) {
  $(id).addEventListener("input", () => {
    delete $(id).dataset.savedValue;
    if (id === "first-run-replay") syncFirstRunRecordingFields();
    else syncFirstRunAudioFields();
  });
}
for (const id of [
  "first-run-resolution",
  "first-run-quality",
  "first-run-fps",
]) $(id).addEventListener("input", syncFirstRunRecordingFields);

$("first-run-pause-no-game").addEventListener("change", () => {
  firstRunPauseEdited = true;
});
$("first-run-test-mic").addEventListener("click", () => testMic("first-run"));
$("first-run-detect-games").addEventListener("click", () => runFirstRunAction(detectFirstRunGames));
$("first-run-start-setup").addEventListener("click", () => {
  if (firstRunBusy) return;
  showFirstRunStep(0);
  $("first-run-next").focus();
});
$("first-run-auto-setup").addEventListener("click", () => runFirstRunAction(applyFirstRunRecommendedSetup));
$("first-run-cancel").addEventListener("click", cancelFirstRunSetup);
$("first-run-setup").addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || !firstRunReplay || firstRunBusy) return;
  event.preventDefault();
  cancelFirstRunSetup();
});
$("first-run-select-all").addEventListener("change", (event) => {
  firstRunSelectedCandidateIds.clear();
  if (event.currentTarget.checked) {
    for (const candidate of firstRunCandidates) {
      firstRunSelectedCandidateIds.add(detectedGameKey(candidate));
    }
  }
  renderFirstRunDetectedGames();
});
$("first-run-back").addEventListener("click", () => runFirstRunAction(async () => {
  await stopFirstRunMicTest();
  showFirstRunStep(firstRunStep - 1);
}));
$("first-run-next").addEventListener("click", () => runFirstRunAction(async () => {
  if (firstRunStep === 0) {
    const error = validateFirstRunBasics();
    if (error) {
      showFirstRunError(error);
      return;
    }
  }
  await stopFirstRunMicTest();
  showFirstRunStep(firstRunStep + 1);
}));
$("first-run-quota").addEventListener("keydown", event => {
  if (event.key === "Enter") {
    event.preventDefault();
    $("first-run-next").click();
  }
});
$("first-run-finish").addEventListener("click", finishFirstRunSetup);
