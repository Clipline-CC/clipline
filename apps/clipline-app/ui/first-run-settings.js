// Draft helpers for the setup wizard. Read the latest Settings snapshot at
// save time, without staging wizard edits in the live Settings form.
function firstRunHotkeyConflict(value) {
  return HOTKEY_FIELD_IDS.some(id =>
    id !== "set-hotkey" && $(id).value === value
  );
}

// Range inputs snap to their step when seeded. Keep the exact saved level
// until the user actually moves the slider.
function seedFirstRunRange(id, value) {
  const input = $(id);
  input.value = String(value);
  input.dataset.savedValue = String(value);
}

function firstRunRange(id) {
  const input = $(id);
  return Number(input.dataset.savedValue ?? input.value);
}

function firstRunRecordingPreset() {
  const resolution = outputResolutionOption($("first-run-resolution").value);
  const smoothness = smoothnessPreset(Number($("first-run-fps").value));
  const quality = recordingQualityPreset(Number($("first-run-quality").value), resolution.id, smoothness.fps);
  return { resolution, quality, smoothness };
}

function validateFirstRunBasics() {
  const hotkey = $("first-run-hotkey").value.trim();
  if (!hotkey) return "Choose a replay button hotkey.";
  if (firstRunHotkeyConflict(hotkey)) {
    return `${hotkey} is already assigned to another shortcut. Choose a different key.`;
  }
  if (!$("first-run-media-dir").value.trim()) return "Choose a media folder with Browse.";
  const quota = $("first-run-quota").value.trim();
  if (!quota || !Number.isFinite(Number(quota)) || Number(quota) < 0) {
    return "Enter a disk quota of 0 GB or more.";
  }
  return "";
}

function firstRunAdvancedRecording() {
  const advanced = currentSettings?.advanced_recording;
  return firstRunReplay && advanced?.enabled ? advanced : null;
}

function firstRunSavedOutputs() {
  return firstRunReplay ? playbackSourcesFromAudio(currentSettings.audio) : [];
}

function firstRunPlaybackSources() {
  const existing = firstRunSavedOutputs();
  const select = $("first-run-output-device");
  if (firstRunReplay && !existing.length && select.value === "none") return [];
  const id = selectedDeviceId(select.id);
  const label = select.selectedOptions[0]?.dataset.deviceName || "Output Audio";
  const volume = firstRunRange("first-run-output-volume");
  return [{ device_id: id, label, volume }, ...existing.slice(1)];
}

function firstRunOutputSummary() {
  if (!$("first-run-output-enabled").checked) return "Off";
  return firstRunPlaybackSources().map((source, index) => {
    const name = index ? source.label : firstRunSelectedText("first-run-output-device");
    return `${name} at ${firstRunVolumeLabel(source.volume)}`;
  }).join(", ") || "No playback devices";
}

function firstRunCaptureValue(settings) {
  if (firstRunReplay && ["display_region", "window_title"].includes(settings.capture_mode)) {
    return "saved";
  }
  return captureSettingsValue(settings);
}

function firstRunGameOptions() {
  const games = currentSettings.games;
  const pause = $("first-run-pause-no-game").checked;
  const turningOn = pause && !(games.auto_detect && games.pause_when_no_game);
  // The wizard shows pause as off while detection is disabled. Keep the
  // saved preference for later unless the user chose a new setting.
  const keepInactivePause = firstRunReplay && !games.auto_detect
    && !firstRunPauseEdited && !firstRunRecommendation;
  return {
    auto_detect: !firstRunReplay || turningOn || games.auto_detect,
    pause_when_no_game: pause || (keepInactivePause && games.pause_when_no_game),
    auto_detect_steam_launches: turningOn || games.auto_detect_steam_launches,
  };
}

function firstRunSettings() {
  const settings = readSettings();
  const target = $("first-run-capture-target").value;
  if (target === "saved") {
    settings.capture_mode = currentSettings.capture_mode;
    settings.capture_region = currentSettings.capture_region;
    settings.window_title = currentSettings.window_title || "";
    settings.capture_display_id = null;
  } else {
    Object.assign(settings, captureSettingsForSelection(target, regionState));
    settings.window_title = "";
  }
  settings.hotkey = $("first-run-hotkey").value.trim();
  settings.media_dir = $("first-run-media-dir").value.trim();
  settings.disk_quota_gb = Number($("first-run-quota").value);
  settings.open_on_startup = $("first-run-startup").checked;
  settings.audio = {
    output_enabled: $("first-run-output-enabled").checked,
    playback_sources: firstRunPlaybackSources(),
    mic_enabled: $("first-run-mic-enabled").checked,
    mic_device_id: selectedDeviceId("first-run-mic-device"),
    mic_volume: firstRunRange("first-run-mic-volume"),
    mic_channels: $("first-run-mic-mono").checked ? "mono" : "stereo",
  };
  settings.buffer_seconds = settings.replay_window_s = firstRunRange("first-run-replay");
  if (!firstRunAdvancedRecording()) {
    const { resolution, quality, smoothness } = firstRunRecordingPreset();
    settings.output_resolution = resolution.id;
    settings.video_quality = quality.id;
    settings.bitrate_mbps = quality.bitrate;
    settings.fps = smoothness.fps;
  }
  if (firstRunRecommendation) settings.replay_storage.mode = "memory";

  Object.assign(settings.games, firstRunGameOptions());
  // Use the choices the user reviewed even if a catalog refresh failed.
  for (const input of document.querySelectorAll("[data-first-run-plugin]")) {
    const id = input.dataset.firstRunPlugin;
    settings.games.plugins[id] = { ...settings.games.plugins[id], enabled: input.checked };
  }
  settings.games.custom_games.push(...firstRunDetectedGameAdditions());
  return settings;
}
