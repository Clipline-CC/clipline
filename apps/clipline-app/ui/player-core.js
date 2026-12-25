// Pure review-player logic: formatting, trim clamping, timeline math, marker
// navigation, keyboard intents. No DOM or native calls — tests/player_core.rs
// evaluates this file with presentation-core.js in Boa, so both stay DOM-free.
const PlayerCore = (() => {
  const MIN_TRIM_GAP_S = 0.1;
  // Float slack when comparing trim spans against MIN_TRIM_GAP_S (1.2 - 1.1 < 0.1).
  const TRIM_RANGE_EPSILON_S = 1e-6;

  // A marker's time only when it really is a finite number. `Number(null)` and
  // `Number("")` are 0, which would plant a phantom marker at the clip start.
  const markerTimeS = (marker) =>
    marker && typeof marker.t_s === "number" && Number.isFinite(marker.t_s) ? marker.t_s : NaN;
  const MARKER_EPSILON_S = 0.05;
  const OVERLAY_HIDE_MS = 2000;
  // The most you can zoom the edit timeline in: the visible window never shrinks
  // below this many seconds (kept above the trim gap so handles stay grabbable).
  const MIN_VIEW_SPAN_S = 1;
  // Auto-scroll the zoomed window to keep the playhead in view: "page" re-pages
  // only when the playhead leaves the window (cheap, the default).
  const DEFAULT_FOLLOW_MODE = "page";
  // How close (in pixels) a drag must be to a salient time before snapping.
  const SNAP_THRESHOLD_PX = 8;
  // Fine-step fallback when the clip's true frame rate is unknown.
  const DEFAULT_FINE_STEP_S = 1 / 60;
  const QUICK_TRIM_WINDOW_S = 30;
  // Entering trim mode frames the moment, not the whole clip: this much lead-up
  // and aftermath around a marker, or this much either side of the playhead.
  const TRIM_BEFORE_MARKER_S = 8;
  const TRIM_AFTER_MARKER_S = 4;
  const TRIM_AROUND_PLAYHEAD_S = 10;
  // A marker farther than this from the playhead is not "the one being looked at".
  const TRIM_NEAR_MARKER_S = 15;
  const AUDIO_SIDECAR_DRIFT_DEADBAND_S = 0.025;

  // YouTube grammar: controls pin while paused, fade when playing and idle.
  const overlayVisible = (paused, idleMs) => paused || idleMs < OVERLAY_HIDE_MS;

  const fmtBytes = (bytes) => {
    const mb = bytes / (1024 * 1024);
    if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
    return `${mb.toFixed(1)} MB`;
  };

  const fmtMegabytes = (megabytes) => fmtBytes(megabytes * 1024 * 1024);

  const fmtQuotaGb = (quotaGb) => {
    const value = Number(quotaGb);
    if (!Number.isFinite(value) || value <= 0) return "no limit";
    if (Number.isInteger(value)) return `${value.toFixed(0)} GB`;
    if (value < 0.1) return `${value.toFixed(2)} GB`;
    return `${value.toFixed(1)} GB`;
  };

  const fmtLibraryStorageUsage = (usedBytes, quotaGb) =>
    `${fmtBytes(usedBytes)} / ${fmtQuotaGb(quotaGb)}`;

  const pathBaseName = (path) => {
    const text = String(path || "").trim();
    if (!text) return "";
    return text.split(/[\\/]/).filter(Boolean).pop() || text;
  };

  // Header-safe clip label: the recorded file name, else the final path segment.
  // Never the full path — folder names leak when the header is screen-shared.
  const clipFileLabel = (clip) => {
    const name = String(clip && clip.name || "").trim();
    if (name) return name;
    return pathBaseName(clip && clip.path);
  };

  // Header meta line under the clip title. The file name is shown only when it adds
  // something the title does not (a title that is the file name would say it twice).
  const reviewClipMetaText = ({ title, fileName, sizeLabel, durationS } = {}) => {
    const stem = (value) => String(value || "").trim().replace(/\.[A-Za-z0-9]{2,4}$/, "").toLowerCase();
    const parts = [];
    if (Number.isFinite(durationS) && durationS > 0) parts.push(fmtDur(durationS));
    if (sizeLabel) parts.push(sizeLabel);
    const name = String(fileName || "").trim();
    if (name && stem(name) !== stem(title)) parts.push(name);
    return parts.join(" · ");
  };

  // What the deck says after an export: the outcome and the new length, not the
  // file name or the keyframe it snapped to.
  const exportSuccessText = (durationS, groupName = "") => {
    const length = !Number.isFinite(durationS) || durationS < 0
      ? ""
      : Math.round(durationS * 10) / 10 < 59.95
        ? `${(Math.round(durationS * 10) / 10).toFixed(1)} s`
        : fmtDur(durationS);
    const lead = groupName ? `Added to “${groupName}”` : "Clip created";
    return length ? `${lead} · ${length}` : lead;
  };

  const windowsClipPathKey = (path) => {
    const text = String(path || "").trim();
    if (!text) return null;
    let normalized = text.replace(/\//g, "\\");
    const lower = normalized.toLowerCase();
    if (lower.startsWith("\\\\?\\unc\\")) {
      normalized = "\\\\" + normalized.slice(8);
    } else if (lower.startsWith("\\\\?\\")) {
      normalized = normalized.slice(4);
    }
    if (!/^[a-z]:\\/i.test(normalized) && !normalized.startsWith("\\\\")) return null;
    return normalized.toLowerCase();
  };

  const sameClipPath = (left, right) => {
    const leftText = String(left || "").trim();
    const rightText = String(right || "").trim();
    if (!leftText || !rightText) return false;
    if (leftText === rightText) return true;
    const leftKey = windowsClipPathKey(leftText);
    const rightKey = windowsClipPathKey(rightText);
    return leftKey !== null && rightKey !== null && leftKey === rightKey;
  };

  function shouldPreloadGroupMember({ duration, currentTime, playbackRate, playing, armed, seeked }) {
    if (!Number.isFinite(duration) || duration <= 0
        || !Number.isFinite(currentTime) || !Number.isFinite(playbackRate) || playbackRate <= 0) {
      return armed;
    }
    const remaining = (duration - currentTime) / playbackRate;
    if (armed) return !(seeked && remaining > 8);
    return playing && remaining <= 5;
  }

  const clipNameStem = PresentationCore.clipNameStem;

  const cloudLibraryEntries = (
    uploads,
    localClips = [],
    cloudClips = [],
    cloudListAuthoritative = false,
  ) => {
    const localPaths = (localClips || []).map((clip) => String(clip && clip.path || ""));
    const localPathAvailable = (path) => localPaths.some((localPath) => sameClipPath(localPath, path));
    const uploadRecords = Object.values(uploads || {});
    const uploadsByLocalId = new Map(
      uploadRecords
        .filter((record) => record && record.local_clip_id)
        .map((record) => [String(record.local_clip_id), record])
    );
    const seenLocalIds = new Set();
    const seenRemoteIds = new Set();
    const entries = [];

    for (const clip of cloudClips || []) {
      if (!clip || (!clip.remote_clip_id && !clip.remote_url)) continue;
      const localId = String(clip.local_clip_id || "");
      const upload = localId ? uploadsByLocalId.get(localId) : null;
      const path = String(clip.path || (upload && upload.path) || "");
      const remoteId = String(clip.remote_clip_id || "");
      if (localId) seenLocalIds.add(localId);
      if (remoteId) seenRemoteIds.add(remoteId);
      const entry = {
        local_clip_id: localId,
        path,
        title: String(clip.title || clipNameStem(pathBaseName(path)) || remoteId || "Cloud clip"),
        remote_url: String(clip.remote_url || ""),
        visibility: ["public", "unlisted", "private"].includes(clip.visibility)
          ? clip.visibility
          : "private",
        upload_status: String(clip.upload_status || "uploaded_processing"),
        updated_at_unix: Number(clip.updated_at_unix) || 0,
        local_available: Boolean(path && localPathAvailable(path)),
        remote_clip_id: remoteId,
      };
      const durationMs = Number(clip.duration_ms);
      if (Number.isFinite(durationMs)) entry.duration_ms = durationMs;
      const fileSizeBytes = Number(clip.file_size_bytes);
      if (Number.isFinite(fileSizeBytes)) entry.file_size_bytes = fileSizeBytes;
      entries.push(entry);
    }

    entries.push(...uploadRecords
      .filter((record) => {
        if (!record || (!record.remote_clip_id && !record.remote_url)) return false;
        if (record.local_clip_id && seenLocalIds.has(String(record.local_clip_id))) return false;
        if (record.remote_clip_id && seenRemoteIds.has(String(record.remote_clip_id))) return false;
        const status = String(record.upload_status || "");
        const active = ["queued", "uploading", "processing", "retrying", "uploaded_processing"]
          .includes(status);
        if (cloudListAuthoritative && !active) return false;
        return status !== "failed" && status !== "not_uploaded";
      })
      .map((record) => {
        const path = String(record.path || "");
        const status = String(record.upload_status || "processing");
        const visibility = ["public", "unlisted", "private"].includes(record.visibility)
          ? record.visibility
          : status === "uploaded_private" ? "private" : "public";
        const entry = {
          local_clip_id: String(record.local_clip_id || ""),
          path,
          title: clipNameStem(pathBaseName(path)) || String(record.remote_clip_id || "Cloud clip"),
          remote_url: String(record.remote_url || ""),
          visibility,
          upload_status: status,
          updated_at_unix: Number(record.updated_at_unix) || 0,
          local_available: localPathAvailable(path),
        };
        const remoteId = String(record.remote_clip_id || "");
        if (remoteId) entry.remote_clip_id = remoteId;
        return entry;
      }));

    return entries.sort((a, b) => b.updated_at_unix - a.updated_at_unix || a.title.localeCompare(b.title));
  };

  // Round the total before splitting so 59.6 carries to "1:00", not "0:60".
  const fmtDur = (s) => {
    if (s == null || !Number.isFinite(s)) return "?";
    const total = Math.round(Math.max(0, s));
    const minutes = Math.floor(total / 60);
    const seconds = total - minutes * 60;
    return `${minutes}:${String(seconds).padStart(2, "0")}`;
  };

  // m:ss.t — the readout/trim precision. Same carry rule, in tenths.
  const fmtTenths = (s) => {
    if (s == null || !Number.isFinite(s)) return "?";
    const tenths = Math.round(Math.max(0, s) * 10);
    const minutes = Math.floor(tenths / 600);
    const rest = tenths - minutes * 600;
    const seconds = Math.floor(rest / 10);
    return `${minutes}:${String(seconds).padStart(2, "0")}.${rest % 10}`;
  };

  const fmtAgo = (nowUnixS, thenUnixS) => {
    const d = Math.max(0, nowUnixS - thenUnixS);
    const ago = (n, unit) => `${n} ${unit}${n === 1 ? "" : "s"} ago`;
    if (d < 60) return "just now";
    if (d < 3600) return ago(Math.floor(d / 60), "minute");
    if (d < 86400) return ago(Math.floor(d / 3600), "hour");
    if (d < 7 * 86400) return ago(Math.floor(d / 86400), "day");
    if (d < 30 * 86400) return ago(Math.floor(d / (7 * 86400)), "week");
    if (d < 365 * 86400) return ago(Math.floor(d / (30 * 86400)), "month");
    return ago(Math.floor(d / (365 * 86400)), "year");
  };

  const settingDurationLabel = (seconds) => {
    const total = Math.max(0, Math.round(seconds || 0));
    if (total < 60) return `${total} sec`;
    const minutes = Math.floor(total / 60);
    const rest = total - minutes * 60;
    const minutePart = `${minutes} min`;
    return rest ? `${minutePart} ${rest} sec` : minutePart;
  };

  const QUALITY_PRESETS = [
    { id: "compact", label: "Compact", hint: "smaller files" },
    { id: "balanced", label: "Balanced", hint: "good default" },
    { id: "sharp", label: "Sharp", hint: "more detail" },
    { id: "maximum", label: "Maximum", hint: "largest files" },
  ];

  const QUALITY_BITRATES_MBPS = {
    source: [6, 12, 24, 40],
    "1440p": [6, 12, 24, 40],
    "1080p": [4, 8, 16, 24],
    "720p": [2.5, 5, 8, 12],
    "480p": [1.5, 3, 5, 8],
  };

  const SMOOTHNESS_PRESETS = [
    { fps: 30, label: "30 FPS", hint: "lighter on the PC" },
    { fps: 60, label: "60 FPS", hint: "good default for most games" },
    { fps: 90, label: "90 FPS", hint: "smoother for high-refresh play" },
    { fps: 120, label: "120 FPS", hint: "best for high-refresh footage" },
  ];

  const OUTPUT_RESOLUTION_OPTIONS = [
    { id: "source", label: "Source", hint: "uses the captured size" },
    { id: "1440p", label: "1440p", hint: "up to 2560 x 1440" },
    { id: "1080p", label: "1080p", hint: "up to 1920 x 1080" },
    { id: "720p", label: "720p", hint: "up to 1280 x 720" },
    { id: "480p", label: "480p", hint: "up to 854 x 480" },
  ];

  const nearestPresetIndex = (presets, value, field) => {
    let best = 0;
    let bestDistance = Infinity;
    for (let i = 0; i < presets.length; i++) {
      const distance = Math.abs(presets[i][field] - value);
      if (distance < bestDistance) {
        best = i;
        bestDistance = distance;
      }
    }
    return best;
  };

  const qualityBitrates = (outputResolution) =>
    QUALITY_BITRATES_MBPS[outputResolutionOption(outputResolution).id] || QUALITY_BITRATES_MBPS.source;

  const recordingQualityPreset = (index, outputResolution = "source", fps = 60) => {
    const clamped = Math.max(0, Math.min(QUALITY_PRESETS.length - 1, Math.round(index || 0)));
    // Keep legacy preset lookup at 60 FPS. Scale only the active Basic rate.
    const base = qualityBitrates(outputResolution)[clamped];
    return { ...QUALITY_PRESETS[clamped], bitrate: Math.max(1, base * fps / 60) };
  };

  const mbpsLabel = (mbps) => {
    const value = Number(mbps);
    if (!Number.isFinite(value)) return "0 Mbps";
    return `${value} Mbps`;
  };

  const normalizeVideoRateControl = (mode) =>
    mode === "constant" ? "constant" : "variable";

  const replaySizeSummary = (seconds, mbps, fps, rateControl, disk = false) => {
    const duration = settingDurationLabel(seconds);
    if (!(mbps >= 1 && mbps <= 100 && Number.isInteger(fps) && fps >= 1 && fps <= 240)) {
      return { size: "", detail: "Enter a valid bitrate and FPS to see the estimate.", buffer: "" };
    }
    // Mbps covers all frames in a second, including at higher frame rates.
    const bytes = seconds * mbps * 1_000_000 / 8;
    const size = `~${fmtBytes(bytes)}`;
    // Match settings::estimated_buffer_bytes. The ring grows as frames arrive.
    const budget = fmtBytes(Math.max(64 * 1024 * 1024, bytes * 2)).replace(".0 ", " ");
    const buffer = disk ? "Replay buffer on disk" : `Replay RAM ${size} · ${budget} budget`;
    const caveat = normalizeVideoRateControl(rateControl) === "variable"
      ? " · Varies by scene" : "";
    return { size, detail: `${duration} at ${fps} FPS · Video only${caveat}`, buffer };
  };

  const rateControlSummary = (mode) =>
    normalizeVideoRateControl(mode) === "constant"
      ? "The encoder aims for a steady target bitrate. Saved files can be smaller when padding is removed."
      : "Quiet scenes usually use less space. Busy scenes can exceed the estimate and shorten the replay window.";

  const recordingQualitySummary = (quality, rateControl = null) => {
    if (rateControl === "variable") {
      return `${quality.label} quality - ${quality.hint}. Variable bitrate (${mbpsLabel(quality.bitrate)} reference).`;
    }
    if (rateControl === "constant") {
      return `${quality.label} quality - ${quality.hint}. Target bitrate of ${mbpsLabel(quality.bitrate)}.`;
    }
    return `${quality.label} quality - ${quality.hint}. ${mbpsLabel(quality.bitrate)}.`;
  };

  const qualityIndexForBitrate = (mbps, outputResolution = "source") => {
    const bitrates = qualityBitrates(outputResolution);
    const presets = QUALITY_PRESETS.map((preset, index) => ({ ...preset, bitrate: bitrates[index] }));
    return nearestPresetIndex(presets, Number(mbps) || bitrates[1], "bitrate");
  };

  const qualityIndexForId = (id) => {
    const index = QUALITY_PRESETS.findIndex((preset) => preset.id === id);
    return index >= 0 ? index : 1;
  };

  const smoothnessPreset = (index) =>
    SMOOTHNESS_PRESETS[Math.max(0, Math.min(SMOOTHNESS_PRESETS.length - 1, Math.round(index || 0)))];

  const smoothnessIndexForFps = (fps) =>
    nearestPresetIndex(SMOOTHNESS_PRESETS, Number(fps) || SMOOTHNESS_PRESETS[1].fps, "fps");

  const outputResolutionOption = (id) =>
    OUTPUT_RESOLUTION_OPTIONS.find((option) => option.id === id) || OUTPUT_RESOLUTION_OPTIONS[0];

  const captureSelectionValue = (settings) => {
    if (settings && settings.capture_mode === "display_monitor") {
      return `display:${settings.capture_display_id || ""}`;
    }
    return settings && settings.capture_mode === "display_region" ? "display_region" : "primary_monitor";
  };

  const captureSettingsForSelection = (value, region) => {
    const selectedDisplay = String(value || "").startsWith("display:");
    return {
      capture_mode: selectedDisplay ? "display_monitor" : value === "display_region" ? "display_region" : "primary_monitor",
      capture_display_id: selectedDisplay ? value.slice("display:".length) : null,
      capture_region: region,
    };
  };

  const captureSourceLabel = (settings) => {
    switch (settings && settings.capture_mode) {
      case "window_title":
        return settings.window_title ? `Window: ${settings.window_title}` : "Window";
      case "display_region":
        return "Display region";
      case "display_monitor":
        return "Full display";
      default:
        return "Desktop";
    }
  };

  const clampTime = (value, duration) => {
    // Unknown duration (metadata not loaded yet) must not clamp seeks to zero.
    const max = duration > 0 ? duration : Number.MAX_SAFE_INTEGER;
    return Math.max(0, Math.min(max, value));
  };

  const SEEK_CONFIRM_TOLERANCE_S = 0.1;

  const createLogicalSeekState = () => ({
    targetTime: null,
    issuedTargetTime: null,
    sourceGeneration: 0,
    metadataGeneration: null,
    // Provenance of `targetTime`: "user" for an explicit reposition, "assignment"
    // for a source's own resume seek.
    targetSource: null,
  });

  const requestLogicalSeek = (state, time, duration) => {
    if (!Number.isFinite(time)) return state;
    return { ...state, targetTime: clampTime(time, duration), targetSource: "user" };
  };

  const beginLogicalSeek = (state, time) => ({ ...state, issuedTargetTime: time });

  const reconcileImmediateSeek = (state, _currentTime, seeking) => seeking
    ? state
    : { ...state, targetTime: null, issuedTargetTime: null, targetSource: null };

  const beginSourceAssignment = (state, sourceGeneration, resumeTime, duration) => {
    const carried = Number.isFinite(state && state.targetTime);
    const requested = carried
      ? state.targetTime
      : Number.isFinite(resumeTime) ? resumeTime : 0;
    return {
      targetTime: clampTime(requested, duration),
      issuedTargetTime: null,
      sourceGeneration,
      metadataGeneration: null,
      // A carried user target keeps its provenance across the replacement;
      // relabelling it would silently downgrade a real reposition.
      targetSource: carried && state.targetSource === "user" ? "user" : "assignment",
    };
  };

  const metadataSeekDecision = (state, sourceGeneration, duration) => {
    if (!state || state.sourceGeneration !== sourceGeneration) {
      return { state, applyTime: null, confirmed: false };
    }
    const targetTime = Number.isFinite(state.targetTime)
      ? clampTime(state.targetTime, duration)
      : null;
    const next = { ...state, targetTime, metadataGeneration: sourceGeneration };
    return { state: next, applyTime: targetTime, confirmed: false };
  };

  const seekedDecision = (state, sourceGeneration, currentTime, duration) => {
    if (!state
        || state.sourceGeneration !== sourceGeneration
        || state.metadataGeneration !== sourceGeneration
        || !Number.isFinite(state.targetTime)
        || !Number.isFinite(currentTime)) {
      return { state, applyTime: null, confirmed: false, confirmedSource: null };
    }
    const targetTime = clampTime(state.targetTime, duration);
    // Browsers can clamp to the seekable range. Only reissue a target that
    // changed while the previous physical seek was in flight.
    if (state.targetTime === state.issuedTargetTime
        || Math.abs(currentTime - targetTime) <= SEEK_CONFIRM_TOLERANCE_S) {
      return {
        state: reconcileImmediateSeek(state, currentTime, false),
        applyTime: null,
        confirmed: true,
        // Reported so the caller can force a sidecar realignment for a user
        // reposition while leaving settlement to the ordinary tolerance path.
        confirmedSource: state.targetSource || null,
      };
    }
    // A completion for a superseded position: re-apply the current target and
    // keep its provenance, so only the real arrival can confirm it.
    return {
      state: { ...state, targetTime },
      applyTime: targetTime,
      confirmed: false,
      confirmedSource: null,
    };
  };

  const logicalPlaybackTime = (state, currentTime, duration) => {
    const time = Number.isFinite(state && state.targetTime)
      ? state.targetTime
      : Number.isFinite(currentTime) ? currentTime : 0;
    return clampTime(time, duration);
  };

  const relativeSeekTarget = (currentTime, logicalTarget, delta, duration) => {
    const base = Number.isFinite(logicalTarget)
      ? logicalTarget
      : Number.isFinite(currentTime) ? currentTime : 0;
    return clampTime(base + (Number.isFinite(delta) ? delta : 0), duration);
  };

  const percentFor = (time, duration) => {
    if (!duration) return 0;
    return Math.max(0, Math.min(100, (time / duration) * 100));
  };

  const timelineTime = (clientX, rectLeft, rectWidth, duration) => {
    if (!(rectWidth > 0)) return 0;
    const x = Math.max(0, Math.min(rectWidth, clientX - rectLeft));
    return clampTime((x / rectWidth) * duration, duration);
  };

  // --- Timeline zoom ---
  // The timeline shows a window [viewStart, viewStart + viewSpan] of the clip.
  // viewSpan === duration is fully zoomed out; smaller spans zoom in. Positions
  // are percentages of the visible window, so off-window content lands outside
  // 0–100% and is clipped by the track. Times stay absolute throughout.

  // Where `time` sits in the visible window, as a percent. Unclamped on purpose:
  // points outside the window return <0 or >100 so the caller can clip them.
  const percentForView = (time, viewStart, viewSpan) => {
    if (!(viewSpan > 0)) return 0;
    return ((time - viewStart) / viewSpan) * 100;
  };

  // Wait for a quarter of a device pixel of travel or the next rounded tenth
  // in the readout. A 12 ms floor still allows 60 Hz without chasing 240 Hz.
  const playheadPaintDelayMs = ({ current, rate, width, span, pixelRatio }) => {
    const perSecond = (width * pixelRatio * rate) / span;
    const nextTenth = (1 - ((current * 10 + 0.5) % 1)) / 10 / rate;
    return Math.max(12, Math.min(0.25 / perSecond, nextTenth) * 1000);
  };

  // Pointer x -> clip time, accounting for the visible window (the zoomed-in
  // counterpart of timelineTime).
  const timelineTimeView = (clientX, rectLeft, rectWidth, viewStart, viewSpan, duration) => {
    if (!(rectWidth > 0)) return clampTime(viewStart, duration);
    const x = Math.max(0, Math.min(rectWidth, clientX - rectLeft));
    return clampTime(viewStart + (x / rectWidth) * viewSpan, duration);
  };

  // Normalize a stored window to a valid one for the current duration: a span of
  // 0 (or any value >= duration) means "whole clip", and the start is pinned so
  // the window never runs past either end.
  const clampView = (viewStart, viewSpan, duration) => {
    if (!(duration > 0)) return { start: 0, span: 0 };
    const span = viewSpan > 0 ? Math.min(viewSpan, duration) : duration;
    const start = Math.max(0, Math.min(duration - span, Number.isFinite(viewStart) ? viewStart : 0));
    return { start, span };
  };

  // Zoom the window by `factor` (>1 zooms out, <1 zooms in) while keeping the
  // clip time under `anchorFrac` (0–1 across the window, e.g. the cursor) fixed.
  const zoomView = (viewStart, viewSpan, duration, anchorFrac, factor, minSpan = MIN_VIEW_SPAN_S) => {
    if (!(duration > 0)) return { start: 0, span: 0 };
    const cur = clampView(viewStart, viewSpan, duration);
    const floor = Math.min(minSpan, duration);
    const nextSpan = Math.max(floor, Math.min(duration, cur.span * factor));
    const frac = Math.max(0, Math.min(1, anchorFrac));
    const anchorTime = cur.start + frac * cur.span;
    return clampView(anchorTime - frac * nextSpan, nextSpan, duration);
  };

  // Slide the window by deltaSeconds, keeping its span. clampView pins it inside
  // the clip, so panning into an edge simply stops and panning while zoomed out
  // (span >= duration) is a natural no-op.
  const panView = (viewStart, viewSpan, duration, deltaSeconds) =>
    clampView(
      (Number.isFinite(viewStart) ? viewStart : 0) +
        (Number.isFinite(deltaSeconds) ? deltaSeconds : 0),
      viewSpan,
      duration
    );

  // A held pointer scrolls up to half a visible window per second. Ease into
  // the 32px edge zones, and cap elapsed time so a stalled frame cannot jump.
  const edgePanView = (clientX, rectLeft, rectWidth, viewStart, viewSpan, duration, elapsedSeconds) => {
    const cur = clampView(viewStart, viewSpan, duration);
    if (!(rectWidth > 0) || !Number.isFinite(clientX) || !Number.isFinite(rectLeft)
        || !(elapsedSeconds > 0) || !Number.isFinite(elapsedSeconds)) return cur;
    const edge = Math.min(32, rectWidth / 4);
    const x = clientX - rectLeft;
    const strength = x < edge ? -Math.min(1, (edge - x) / edge)
      : x > rectWidth - edge ? Math.min(1, (x - rectWidth + edge) / edge) : 0;
    return panView(cur.start, cur.span, duration,
      strength * cur.span * 0.5 * Math.min(elapsedSeconds, 0.05));
  };

  // A window that frames [startS, endS] with padding on each side, floored to the
  // min span and clamped to the clip — the "zoom to selection" target.
  const viewForRange = (startS, endS, duration, paddingFrac = 0.05, minSpan = MIN_VIEW_SPAN_S) => {
    if (!(duration > 0)) return { start: 0, span: 0 };
    const lo = Math.min(startS, endS);
    const hi = Math.max(startS, endS);
    const rangeSpan = Math.max(0, hi - lo);
    const padded = rangeSpan + rangeSpan * paddingFrac * 2;
    const span = Math.max(Math.min(minSpan, duration), Math.min(duration, padded));
    const center = (lo + hi) / 2;
    return clampView(center - span / 2, span, duration);
  };

  // Keep the playhead in view during playback. "page" re-pages only once the
  // playhead leaves the window; "smooth" centers it; "none" leaves it alone.
  // Zoomed out (span >= duration) is always a no-op.
  const followView = (viewStart, viewSpan, duration, playhead, mode) => {
    const cur = clampView(viewStart, viewSpan, duration);
    if (!(duration > 0) || cur.span >= duration) return cur;
    const ph = clampTime(playhead, duration);
    const end = cur.start + cur.span;
    if (mode === "smooth") {
      return clampView(ph - cur.span * 0.5, cur.span, duration);
    }
    if (mode === "page") {
      if (ph < cur.start || ph > end) {
        return clampView(ph - cur.span * 0.1, cur.span, duration);
      }
    }
    return cur;
  };

  // Snap t to the nearest candidate within a pixel tolerance (converted to
  // seconds via pxPerSec, so the feel is constant at any zoom). Returns the
  // possibly-snapped time and what it hit.
  const snapTime = (t, candidates, pxPerSec, thresholdPx = SNAP_THRESHOLD_PX) => {
    if (!(pxPerSec > 0) || !candidates || !candidates.length) {
      return { t, snapped: false, target: null };
    }
    const tolerance = thresholdPx / pxPerSec;
    let best = null;
    let bestDist = Infinity;
    for (const c of candidates) {
      const d = Math.abs(c - t);
      if (d < bestDist) {
        bestDist = d;
        best = c;
      }
    }
    if (best != null && bestDist <= tolerance) {
      return { t: best, snapped: true, target: best };
    }
    return { t, snapped: false, target: null };
  };

  // Salient times a drag can snap to: clip ends, markers, the playhead, and the
  // trim edges. `excludeEdge` ("in"|"out"|"playhead", or an array) drops the
  // element being dragged so it never snaps to its own previous position.
  const snapCandidates = (duration, markers, playhead, trimStart, trimEnd, excludeEdge) => {
    const exclude = new Set(
      Array.isArray(excludeEdge) ? excludeEdge : excludeEdge ? [excludeEdge] : []
    );
    const out = [0];
    if (duration > 0) out.push(duration);
    for (const m of markers || []) {
      if (m && Number.isFinite(m.t_s)) out.push(m.t_s);
    }
    if (!exclude.has("playhead") && Number.isFinite(playhead)) out.push(playhead);
    if (!exclude.has("in") && Number.isFinite(trimStart)) out.push(trimStart);
    if (!exclude.has("out") && Number.isFinite(trimEnd)) out.push(trimEnd);
    return [...new Set(out)].sort((a, b) => a - b);
  };

  // Seconds per frame from a frame rate; falls back when fps is unknown (HTML
  // <video> doesn't expose it) so fine-stepping always does something sane.
  const frameStep = (fps, fallback = 1 / 30) =>
    Number.isFinite(fps) && fps > 0 ? 1 / fps : fallback;

  // Sorted-unique navigation stops for Up/Down jumps: clip ends, trim edges, and
  // markers — shaped like markers ({t_s}) so nextMarker/prevMarker can traverse.
  const editPoints = (markers, trimStart, trimEnd, duration) => {
    const out = [0];
    if (duration > 0) out.push(duration);
    if (Number.isFinite(trimStart)) out.push(trimStart);
    if (Number.isFinite(trimEnd)) out.push(trimEnd);
    for (const m of markers || []) {
      if (m && Number.isFinite(m.t_s)) out.push(m.t_s);
    }
    return [...new Set(out)].sort((a, b) => a - b).map((t) => ({ t_s: t }));
  };

  const resolveTrim = (start, end, duration) => {
    let nextStart = clampTime(Number.isFinite(start) ? start : 0, duration);
    let nextEnd = clampTime(
      Number.isFinite(end) && end > 0 ? end : duration,
      duration
    );
    if (duration && nextEnd <= nextStart) {
      nextEnd = Math.min(duration, nextStart + MIN_TRIM_GAP_S);
    }
    if (nextEnd <= nextStart) {
      nextStart = Math.max(0, nextEnd - MIN_TRIM_GAP_S);
    }
    return { start: nextStart, end: nextEnd };
  };

  const quickTrimRange = (playhead, duration, windowS = QUICK_TRIM_WINDOW_S) => {
    if (!(duration > 0)) return { start: 0, end: 0 };
    const span = Math.min(duration, Math.max(MIN_TRIM_GAP_S, windowS));
    const center = clampTime(Number.isFinite(playhead) ? playhead : 0, duration);
    const start = Math.max(0, Math.min(duration - span, center - span / 2));
    return { start, end: start + span };
  };

  // Where a fresh trim starts. A range the user already made for this clip wins;
  // otherwise frame the active (or nearest) marker, or the playhead when no
  // marker is within reach. The window slides to stay inside the clip rather than
  // shrinking, and a clip shorter than the window is simply the whole clip.
  const trimEntryRange = ({
    duration,
    playhead,
    markers,
    activeMarkerS = null,
    remembered = null,
  } = {}) => {
    const dur = Number(duration);
    if (!Number.isFinite(dur) || !(dur > 0)) return { start: 0, end: 0, source: "playhead" };
    if (remembered) {
      const start = Number(remembered.start);
      const end = Number(remembered.end);
      if (Number.isFinite(start) && Number.isFinite(end) && start >= 0) {
        // Judge the range as it will be shown (clamped to the clip), with a
        // rounding tolerance so a legal minimum-length range such as
        // 29.9..30 or 1.1..1.2 is not discarded by float error.
        const kept = resolveTrim(start, end, dur);
        if (start < dur - MIN_TRIM_GAP_S + TRIM_RANGE_EPSILON_S && kept.end - kept.start >= MIN_TRIM_GAP_S - TRIM_RANGE_EPSILON_S
            && end - start >= MIN_TRIM_GAP_S - TRIM_RANGE_EPSILON_S) {
          return { ...kept, source: "remembered" };
        }
      }
    }
    const here = Number.isFinite(Number(playhead)) ? clampTime(Number(playhead), dur) : 0;
    let anchor = Number.isFinite(activeMarkerS) ? clampTime(activeMarkerS, dur) : null;
    if (anchor === null) {
      let best = Infinity;
      for (const marker of Array.isArray(markers) ? markers : []) {
        const t = markerTimeS(marker);
        if (!Number.isFinite(t)) continue;
        const distance = Math.abs(t - here);
        if (distance <= TRIM_NEAR_MARKER_S && distance < best) {
          best = distance;
          anchor = clampTime(t, dur);
        }
      }
    }
    const fromMarker = anchor !== null;
    const before = fromMarker ? TRIM_BEFORE_MARKER_S : TRIM_AROUND_PLAYHEAD_S;
    const after = fromMarker ? TRIM_AFTER_MARKER_S : TRIM_AROUND_PLAYHEAD_S;
    const centre = fromMarker ? anchor : here;
    const span = Math.min(dur, before + after);
    const start = Math.max(0, Math.min(dur - span, centre - before));
    return { start, end: start + span, source: fromMarker ? "marker" : "playhead" };
  };

  const trimPlaybackStopTime = (trimMode, paused, currentTime, trimEnd) =>
    trimMode && !paused && Number.isFinite(currentTime) && currentTime >= trimEnd ? trimEnd : null;

  const trimDrag = (kind, time, start, end, duration) => {
    if (!(duration > 0)) return { start: 0, end: 0 };
    if (kind === "in") {
      return resolveTrim(Math.min(time, end - MIN_TRIM_GAP_S), end, duration);
    }
    return resolveTrim(start, Math.max(time, start + MIN_TRIM_GAP_S), duration);
  };

  // What the timeline does when the media's real duration arrives. The sidecar
  // duration and the container's often differ by a frame or two, and Trim can be
  // entered before metadata exists, so a changed duration must not wipe a Trim
  // range the user is already working on:
  //  - "keep":    nothing changed (or no usable duration yet)
  //  - "reset":   not trimming; the range is simply the whole clip
  //  - "reclamp": trimming with a framed view; clamp the range to the new length
  //  - "reframe": trimming before any duration was known; frame it now
  const metadataDurationPlan = ({ trimActive = false, viewDuration = null, duration } = {}) => {
    const dur = Number(duration);
    if (!Number.isFinite(dur) || !(dur > 0)) return "keep";
    if (viewDuration === dur) return "keep";
    if (!trimActive) return "reset";
    return Number(viewDuration) > 0 ? "reclamp" : "reframe";
  };

  // Entering Trim from the I/O keys: frame from the playhead (a remembered range
  // only counts while the playhead sits inside it, so I at 15 s inside a kept
  // 10-20 s still trims 15-20), then apply the bound at the playhead. The
  // result always contains the playhead edge, so the view can zoom to it.
  const trimEntryWithBound = ({ bound, duration, playhead, remembered = null } = {}) => {
    const dur = Number(duration);
    if (!Number.isFinite(dur) || !(dur > 0)) return { start: 0, end: 0, source: "playhead" };
    const here = Number.isFinite(Number(playhead)) ? clampTime(Number(playhead), dur) : 0;
    const rStart = remembered ? Number(remembered.start) : NaN;
    const rEnd = remembered ? Number(remembered.end) : NaN;
    const inside = Number.isFinite(rStart) && Number.isFinite(rEnd)
      && here >= rStart - TRIM_RANGE_EPSILON_S && here <= rEnd + TRIM_RANGE_EPSILON_S;
    const base = trimEntryRange({
      duration: dur,
      playhead: here,
      markers: [],
      remembered: inside ? remembered : null,
    });
    const next = trimDrag(bound === "out" ? "out" : "in", here, base.start, base.end, dur);
    return { ...next, source: base.source };
  };

  // Slide the whole selection so its start lands at newStart, preserving its
  // length and clamping so it never runs past either end of the clip.
  const slideTrim = (start, end, newStart, duration) => {
    const len = Math.max(0, end - start);
    const max = (duration > 0 ? duration : len) - len;
    const s = Math.max(0, Math.min(max, Number.isFinite(newStart) ? newStart : start));
    return { start: s, end: s + len };
  };

  const trimSummary = (start, end) =>
    `keeps ${fmtTenths(start)} – ${fmtTenths(end)} · ${Math.max(0, end - start).toFixed(1)} s`;

  const nextMarker = (markers, currentS) => {
    if (!markers.length) return null;
    for (const m of markers) {
      if (m.t_s > currentS + MARKER_EPSILON_S) return m;
    }
    return markers[0];
  };

  const prevMarker = (markers, currentS) => {
    if (!markers.length) return null;
    for (let i = markers.length - 1; i >= 0; i--) {
      if (markers[i].t_s < currentS - MARKER_EPSILON_S) return markers[i];
    }
    return markers[markers.length - 1];
  };

  const markerSummary = (markers) => {
    if (!markers.length) return "no markers";
    return markers.length === 1 ? "1 marker" : `${markers.length} markers`;
  };

  // Which marker leads a cluster: the moment worth seeing wins over the noise
  // around it (a multikill over the kills it summarises).
  const CLUSTER_CATEGORY_RANK = {
    spree: 7, objective: 6, bookmark: 5, structure: 4, kill: 3, assist: 2, death: 1, info: 0,
  };
  const markerClusterRank = (marker, presentation = null) =>
    ownObjectValue(CLUSTER_CATEGORY_RANK, markerCategoryFor(marker, presentation)) || 0;

  // Markers that would paint on top of each other collapse into one cluster so
  // none is hidden: same instant, or closer than `minGapPx` to the cluster's first
  // marker. Only markers inside the visible window take part.
  const clusterTimelineMarkers = (markers, {
    view,
    widthPx = 0,
    minGapPx = 18,
    presentation = null,
  } = {}) => {
    const span = view && Number(view.span) > 0 ? Number(view.span) : 0;
    const start = view && Number.isFinite(Number(view.start)) ? Number(view.start) : 0;
    if (!span) return [];
    const pxPerSecond = widthPx > 0 ? widthPx / span : 0;
    const visible = (Array.isArray(markers) ? markers : [])
      .filter((m) => Number.isFinite(markerTimeS(m)))
      .map((marker, index) => ({ marker, index, t: markerTimeS(marker) }))
      .filter(({ t }) => {
        const percent = percentForView(t, start, span);
        return percent >= -2 && percent <= 102;
      })
      .sort((a, b) => a.t - b.t || a.index - b.index);
    const clusters = [];
    for (const { marker, t } of visible) {
      const open = clusters[clusters.length - 1];
      const gapS = open ? t - open.t_s : Infinity;
      const merges = open && (gapS < MARKER_EPSILON_S
        || (pxPerSecond > 0 && gapS * pxPerSecond < minGapPx));
      if (merges) {
        open.markers.push(marker);
        open.count++;
        if (markerClusterRank(marker, presentation) > markerClusterRank(open.top, presentation)) {
          open.top = marker;
        }
      } else {
        clusters.push({
          t_s: t,
          leftPercent: percentForView(t, start, span),
          count: 1,
          markers: [marker],
          top: marker,
        });
      }
    }
    return clusters;
  };

  const markerHeadline = (marker, presentation = null) => {
    const label = marker && marker.pluginMarker && typeof marker.label === "string" && marker.label.trim()
      ? marker.label.trim()
      : markerLabel(marker && marker.kind, presentation);
    const victim = marker && typeof marker.victim === "string" ? marker.victim.trim() : "";
    return victim ? `${label} → ${victim}` : label;
  };

  // "3K Multikill · 0:20": what it is and when, for hover/focus on the timeline.
  const markerTooltipText = (marker, presentation = null) =>
    `${markerHeadline(marker, presentation)} · ${fmtDur(marker && marker.t_s)}`;

  const markerClusterTooltipLines = (markers, presentation = null, limit = 6) => {
    const list = Array.isArray(markers) ? markers : [];
    const lines = list.slice(0, limit).map((marker) => markerTooltipText(marker, presentation));
    if (list.length > limit) lines.push(`+${list.length - limit} more`);
    return lines;
  };

  const rawPlays = (plays) => Array.isArray(plays) ? plays : [];

  const playTitle = (play) => {
    const artist = String(play && play.artist || "").trim();
    const title = String(play && play.title || "").trim();
    const difficulty = String(play && play.difficulty || "").trim();
    const song = artist && title ? `${artist} - ${title}` : (title || artist || "osu! play");
    return difficulty ? `${song} [${difficulty}]` : song;
  };

  const playArtistTitle = (play) => {
    const artist = String(play && play.artist || "").trim();
    const title = String(play && play.title || "").trim();
    return artist && title ? `${artist} - ${title}` : (title || artist || "osu! play");
  };

  const playDifficulty = (play) => String(play && play.difficulty || "").trim();

  const displayableMods = (play) => {
    const ignored = new Set(["CL", "NM", "NOMOD"]);
    return Array.isArray(play && play.mods)
      ? play.mods
        .map((mod) => String(mod || "").trim().toUpperCase())
        .filter((mod) => mod && !ignored.has(mod))
      : [];
  };

  const playMods = (play) => {
    const mods = displayableMods(play);
    return mods.length ? `+${mods.join("")}` : "";
  };

  const playStarRating = (play) => {
    const raw = Number(play && (play.star_rating || play.starRating));
    return Number.isFinite(raw) && raw > 0 ? `${raw.toFixed(2)}★` : "";
  };

  const playCoverUrl = (play, options = {}) => {
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    const explicit = String(play && (play.cover_url || play.coverUrl) || "").trim();
    if (explicit) {
      return resolveImageRef(explicit, {
        sink: "img",
        allowLocalAsset: false,
        allowDataUrl: false,
        allowedHosts: ["assets.ppy.sh"],
        proxyUrl,
      });
    }
    const beatmapsetId = Number(play && (play.beatmapset_id || play.beatmapsetId));
    if (!Number.isFinite(beatmapsetId) || beatmapsetId <= 0) return "";
    return resolveImageRef(
      `https://assets.ppy.sh/beatmaps/${Math.trunc(beatmapsetId)}/covers/list.jpg`,
      {
        sink: "img",
        allowLocalAsset: false,
        allowDataUrl: false,
        allowedHosts: ["assets.ppy.sh"],
        proxyUrl,
      },
    );
  };

  const playAccuracy = (play) => {
    const raw = Number(play && play.accuracy);
    if (!Number.isFinite(raw) || raw < 0) return "";
    const percent = raw <= 1 ? raw * 100 : raw;
    return `${percent.toFixed(2)}%`;
  };

  const playPp = (play) => {
    const pp = Number(play && play.pp);
    return Number.isFinite(pp) && pp > 0 ? `${Math.round(pp)}pp` : "";
  };

  const playRank = (play) => String(play && play.rank || "").trim();

  const playIncomplete = (play) => {
    if (play && play.passed) return "";
    if (playPp(play)) return "";
    return playRank(play).toUpperCase() === "F" ? "" : "Incomplete";
  };

  const playDetails = (play) => {
    const parts = [
      playIncomplete(play) || (play && play.passed ? "Passed" : "Failed"),
      playRank(play),
      playAccuracy(play),
      playPp(play),
      playMods(play),
    ].filter(Boolean);
    return parts.join(" · ");
  };

  const normalizedPlay = (play, index, duration = 0) => {
    const startRaw = Number(play && play.t_start_s);
    if (!Number.isFinite(startRaw)) return null;
    const endRaw = Number(play && play.t_end_s);
    const hasEnd = Number.isFinite(endRaw);
    const start = clampTime(startRaw, duration);
    const end = hasEnd ? Math.max(start, clampTime(endRaw, duration)) : start;
    const externalId = String(play && play.external_id || play && play.id || `play-${index}`);
    return {
      externalId,
      play,
      start,
      end,
      hasEnd,
      title: playTitle(play),
      details: playDetails(play),
      estimated: Boolean(play && play.derived_start),
      incomplete: Boolean(playIncomplete(play)),
    };
  };

  const normalizedPlays = (plays, duration = 0) => rawPlays(plays)
    .map((play, index) => normalizedPlay(play, index, duration))
    .filter(Boolean)
    .sort((a, b) => a.start - b.start || a.end - b.end || a.externalId.localeCompare(b.externalId));

  const playBlocks = (plays, duration = 0) => normalizedPlays(plays, duration).map((play) => ({
    ...play,
    leftPct: percentFor(play.start, duration),
    widthPct: play.hasEnd ? Math.max(0, percentFor(play.end, duration) - percentFor(play.start, duration)) : 0,
  }));

  const playRailItem = (play, options = {}) => {
    const normalized = normalizedPlay(play, 0, 0);
    if (!normalized) return { title: "osu! play", meta: "", time: "" };
    const time = normalized.hasEnd
      ? `${fmtTenths(normalized.start)}-${fmtTenths(normalized.end)}`
      : fmtTenths(normalized.start);
    return {
      title: normalized.title,
      artistTitle: playArtistTitle(play),
      difficulty: playDifficulty(play),
      mods: playMods(play),
      starRating: playStarRating(play),
      coverUrl: playCoverUrl(play, options),
      rank: playRank(play),
      pp: playPp(play),
      accuracy: playAccuracy(play),
      meta: [
        playRank(play),
        playIncomplete(play),
        playPp(play),
        playAccuracy(play),
      ].filter(Boolean).join(" ▸ "),
      time,
    };
  };

  const playExportRange = (play) => {
    if (play && play.pluginInterval) {
      if (!play.exportable || !play.hasEnd) return null;
      const start = Number(play.start);
      const end = Number(play.end);
      if (!Number.isFinite(start) || !Number.isFinite(end) || !(end > start)) return null;
      return { start, end };
    }
    const normalized = normalizedPlay(play, 0, 0);
    if (!normalized || !normalized.hasEnd || !(normalized.end > normalized.start)) return null;
    return { start: normalized.start, end: normalized.end };
  };

  const playSummary = (plays) => {
    const count = rawPlays(plays).length;
    if (!count) return "no submitted plays";
    return count === 1 ? "1 submitted play" : `${count} submitted plays`;
  };

  const playResultSummary = (plays) => {
    const list = rawPlays(plays);
    const passed = list.filter((play) => play && play.passed).length;
    const incomplete = list.filter((play) => playIncomplete(play)).length;
    const failed = Math.max(0, list.length - passed - incomplete);
    const parts = [];
    if (passed) parts.push(`${passed} ${passed === 1 ? "pass" : "passes"}`);
    if (incomplete) parts.push(`${incomplete} incomplete`);
    if (failed) parts.push(`${failed} ${failed === 1 ? "fail" : "fails"}`);
    return parts.join(" · ");
  };

  const lastAtOrBefore = (list, time, timeOf) => {
    let low = 0;
    let high = list.length;
    while (low < high) {
      const mid = Math.floor((low + high) / 2);
      if (timeOf(list[mid]) <= time) low = mid + 1;
      else high = mid;
    }
    return low - 1;
  };

  const playEndsThrough = new WeakMap();
  const playActiveIndex = (plays, currentTime, selectedIndex = -1, preNormalized = false) => {
    const list = preNormalized ? plays : normalizedPlays(plays);
    const current = Number(currentTime);
    if (!Number.isFinite(current)) return -1;
    const selected = Number(selectedIndex);
    if (Number.isInteger(selected) && selected >= 0 && selected < list.length) return selected;
    let ends = playEndsThrough.get(list);
    if (!ends) {
      let maxEnd = -Infinity;
      ends = list.map((play) => {
        maxEnd = Math.max(maxEnd, play.hasEnd ? play.end : play.start + MARKER_EPSILON_S);
        return maxEnd;
      });
      playEndsThrough.set(list, ends);
    }
    // The latest containing play wins. A shorter overlap may have ended, so
    // look back only while an earlier play can still cover the playhead.
    const last = lastAtOrBefore(list, current + MARKER_EPSILON_S, (play) => play.start);
    for (let index = last; index >= 0 && ends[index] >= current; index -= 1) {
      const play = list[index];
      const contains = play.hasEnd
        ? current >= play.start && current <= play.end
        : Math.abs(current - play.start) <= MARKER_EPSILON_S;
      if (contains) return index;
    }
    return -1;
  };

  const gameEventActiveIndex = (markers, currentTime, selectedIndex = -1) => {
    const list = Array.isArray(markers) ? markers : [];
    if (!list.length) return -1;
    const t = Number.isFinite(currentTime) ? currentTime : 0;
    const selected = Number(selectedIndex);
    if (Number.isInteger(selected) && selected >= 0 && selected < list.length) {
      const selectedTime = Number(list[selected].t_s) || 0;
      if (t < selectedTime - 0.15) return selected;
    }
    return lastAtOrBefore(list, t + 0.15, (marker) => Number(marker.t_s) || 0);
  };

  const audioTrackId = (track) => String((track && track.id) || "");

  const audioTrackKind = (track) => String((track && track.kind) || "");

  const normalizedAudioTracks = (tracks) => Array.isArray(tracks) ? tracks : [];

  const isMixedOutputTrack = (track) =>
    audioTrackId(track) === "output" && audioTrackKind(track) === "output";

  const isProcessOutputTrack = (track) =>
    audioTrackKind(track) === "process_output" || audioTrackId(track).startsWith("process:");

  const processOutputTracks = (tracks) => normalizedAudioTracks(tracks).filter(isProcessOutputTrack);

  const hasSplitOutputTracks = (tracks) =>
    normalizedAudioTracks(tracks).some(isMixedOutputTrack) && processOutputTracks(tracks).length > 0;

  const audioIdSet = (selectedIds) =>
    new Set((Array.isArray(selectedIds) ? selectedIds : []).map((id) => String(id)));

  const selectedAudioTrackIds = (tracks, selectedIds) => {
    const selected = audioIdSet(selectedIds);
    const splitOutput = hasSplitOutputTracks(tracks);
    const processOutputSelected = processOutputTracks(tracks)
      .some((track) => selected.has(audioTrackId(track)));
    return normalizedAudioTracks(tracks)
      .filter((track) => {
        const id = audioTrackId(track);
        return id && selected.has(id)
          && !(splitOutput && processOutputSelected && isMixedOutputTrack(track));
      })
      .map(audioTrackId);
  };

  const defaultAudioTrackIds = (tracks) => {
    const splitOutput = hasSplitOutputTracks(tracks);
    return normalizedAudioTracks(tracks)
      .filter((track) => audioTrackId(track) && !(splitOutput && isProcessOutputTrack(track)))
      .map(audioTrackId);
  };

  const directPlaybackAudioTrackIds = (tracks) => {
    const normalized = normalizedAudioTracks(tracks);
    const streamZero = normalized.find((track) =>
      track && track.track_index === 0 && audioTrackId(track));
    const direct = streamZero || normalized.find((track) => audioTrackId(track));
    return direct ? [audioTrackId(direct)] : [];
  };

  const selectedReviewAudioTrackIds = (tracks, selectedIds) => {
    const selected = audioIdSet(selectedIds);
    const valid = normalizedAudioTracks(tracks).map(audioTrackId).filter(Boolean);
    return valid.filter((id) => selected.has(id));
  };

  const reviewSelectionNeedsPreview = (tracks, selectedIds) => {
    const selected = selectedReviewAudioTrackIds(tracks, selectedIds);
    const direct = directPlaybackAudioTrackIds(tracks);
    return selected.length !== direct.length
      || selected.some((id, index) => id !== direct[index]);
  };

  const reviewAudioTrackRowState = (track, tracks, selectedIds) => ({
    checked: selectedReviewAudioTrackIds(tracks, selectedIds).includes(audioTrackId(track)),
    indeterminate: false,
  });

  const applyReviewAudioTrackToggle = (tracks, selectedIds, trackId, checked) => {
    const allTracks = normalizedAudioTracks(tracks);
    const selected = new Set(selectedReviewAudioTrackIds(allTracks, selectedIds));
    const track = allTracks.find((candidate) => audioTrackId(candidate) === String(trackId));
    if (!track) return [...selected];
    if (checked && isMixedOutputTrack(track) && hasSplitOutputTracks(allTracks)) {
      for (const processTrack of processOutputTracks(allTracks)) {
        selected.delete(audioTrackId(processTrack));
      }
    }
    if (checked && isProcessOutputTrack(track) && hasSplitOutputTracks(allTracks)) {
      for (const candidate of allTracks) {
        if (isMixedOutputTrack(candidate)) selected.delete(audioTrackId(candidate));
      }
    }
    if (checked) selected.add(audioTrackId(track));
    else selected.delete(audioTrackId(track));
    return selectedReviewAudioTrackIds(allTracks, [...selected]);
  };

  const reviewAudioTrackSelectedRowCount = (tracks, selectedIds) =>
    normalizedAudioTracks(tracks).filter((track) =>
      reviewAudioTrackRowState(track, tracks, selectedIds).checked
    ).length;

  const selectionNeedsPreview = (tracks, selectedIds) => {
    const sourceIds = normalizedAudioTracks(tracks).map(audioTrackId).filter(Boolean);
    if (sourceIds.length > 1) return true;
    const selected = selectedAudioTrackIds(tracks, selectedIds);
    return sourceIds.length !== selected.length || sourceIds.some((id, index) => id !== selected[index]);
  };

  const audioTrackRowState = (track, tracks, selectedIds) => {
    const selected = audioIdSet(selectedIds);
    if (hasSplitOutputTracks(tracks) && isMixedOutputTrack(track)) {
      if (selected.has(audioTrackId(track))) {
        return { checked: true, indeterminate: false };
      }
      const processIds = processOutputTracks(tracks).map(audioTrackId).filter(Boolean);
      const checkedCount = processIds.filter((id) => selected.has(id)).length;
      return {
        checked: processIds.length > 0 && checkedCount === processIds.length,
        indeterminate: checkedCount > 0 && checkedCount < processIds.length,
      };
    }
    return { checked: selected.has(audioTrackId(track)), indeterminate: false };
  };

  const applyAudioTrackToggle = (tracks, selectedIds, trackId, checked) => {
    const allTracks = normalizedAudioTracks(tracks);
    const selected = audioIdSet(selectedIds);
    const track = allTracks.find((candidate) => audioTrackId(candidate) === String(trackId));
    if (!track) return selectedAudioTrackIds(allTracks, [...selected]);

    if (hasSplitOutputTracks(allTracks) && isMixedOutputTrack(track)) {
      selected.delete(audioTrackId(track));
      for (const processTrack of processOutputTracks(allTracks)) {
        const id = audioTrackId(processTrack);
        if (!id) continue;
        if (checked) selected.add(id);
        else selected.delete(id);
      }
    } else if (checked) {
      selected.add(audioTrackId(track));
    } else {
      selected.delete(audioTrackId(track));
    }

    return selectedAudioTrackIds(allTracks, [...selected]);
  };

  const audioTrackSelectedRowCount = (tracks, selectedIds) =>
    normalizedAudioTracks(tracks).filter((track) =>
      audioTrackRowState(track, tracks, selectedIds).checked
    ).length;

  // EventKind variant name -> visual category. Unknown kinds degrade to info.
  // Categories also drive the review filters, so annotation echoes that arrive
  // alongside a real kill event (FirstBlood rides with its ChampionKill) must
  // not share the kill category or they'd render twice.
  const DEFAULT_MARKER_KINDS = {
    ChampionKill: "kill",
    ChampionAssist: "assist",
    ChampionDeath: "death",
    FirstBlood: "spree",
    Multikill: "spree",
    Ace: "spree",
    DragonKill: "objective",
    HeraldKill: "objective",
    BaronKill: "objective",
    TurretKilled: "structure",
    InhibKilled: "structure",
    FirstBrick: "structure",
    // User-placed, not game-derived. It has its own category so the review
    // filters (which key on category) can never hide it.
    Bookmark: "bookmark",
  };
  const DEFAULT_MARKER_CATEGORIES = {
    kill: { singular: "kill", plural: "kills", glyph: "✕" },
    assist: { singular: "assist", plural: "assists", glyph: "+" },
    death: { singular: "death", plural: "deaths", glyph: "✕" },
    spree: { singular: "spree", plural: "sprees", glyph: "★" },
    objective: { singular: "objective", plural: "objectives", glyph: "◆" },
    structure: { singular: "structure", plural: "structures", glyph: "▣" },
    bookmark: { singular: "bookmark", plural: "bookmarks", glyph: "⚑" },
    info: { singular: "event", plural: "events", glyph: "•" },
  };
  const BOOKMARK_KIND = "Bookmark";

  const PRESENTATION_KEY = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/;
  const ownObjectValue = (object, key) => typeof key === "string"
    && PRESENTATION_KEY.test(key)
    && key !== "constructor"
    && key !== "prototype"
    && typeof object === "object"
    && object !== null
    && Object.prototype.hasOwnProperty.call(object, key)
      ? object[key]
      : undefined;

  const markerKindConfig = (kind, presentation) => {
    const configured = ownObjectValue(presentation && presentation.marker_kinds, kind);
    return configured && typeof configured === "object" ? configured : {};
  };

  const markerCategoryConfig = (category, presentation) => {
    const configured = ownObjectValue(presentation && presentation.marker_categories, category);
    return configured && typeof configured === "object" ? configured : {};
  };

  const markerCategory = (kind, presentation) => {
    const configured = markerKindConfig(kind, presentation);
    return String(configured.category || ownObjectValue(DEFAULT_MARKER_KINDS, kind) || "info");
  };

  const markerCategoryFor = (marker, presentation = null) => {
    if (
      marker
      && marker.pluginMarker
      && typeof marker.category === "string"
      && ownObjectValue(DEFAULT_MARKER_CATEGORIES, marker.category)
    ) {
      return marker.category;
    }
    return markerCategory(marker && marker.kind, presentation);
  };

  const markerCategoryMeta = (category, presentation) => {
    const configured = markerCategoryConfig(category, presentation);
    const fallback = ownObjectValue(DEFAULT_MARKER_CATEGORIES, category) || DEFAULT_MARKER_CATEGORIES.info;
    return {
      singular: String(configured.singular || fallback.singular),
      plural: String(configured.plural || fallback.plural),
      glyph: String(configured.glyph || fallback.glyph),
    };
  };

  const markerStyle = (kind, presentation = null) => {
    const configured = markerKindConfig(kind, presentation);
    const cls = markerCategory(kind, presentation);
    const category = markerCategoryMeta(cls, presentation);
    return { glyph: String(configured.glyph || category.glyph), cls };
  };

  const timelineCategoryVisible = (category, filter) => !filter
    || (filter.categories.has(category) ? filter.categories.get(category) : filter.defaultVisible);

  const filterTimelineMarkers = (markers, filter, presentation = null) =>
    markers.filter((marker) => timelineCategoryVisible(markerCategoryFor(marker, presentation), filter));

  const timelineMarkerOptions = (markers, filter, presentation = null) => {
    const options = new Map();
    for (const marker of markers) {
      const category = markerCategoryFor(marker, presentation);
      if (!options.has(category)) {
        options.set(category, {
          category,
          label: markerCategoryMeta(category, presentation).plural,
          count: 0,
          selected: timelineCategoryVisible(category, filter),
        });
      }
      options.get(category).count++;
    }
    return [...options.values()];
  };

  const markerDigest = (markers, presentation = null) => {
    const counts = {};
    for (const m of markers) {
      const cls = markerCategoryFor(m, presentation);
      counts[cls] = (counts[cls] || 0) + 1;
    }
    const configuredOrder = Object.keys((presentation && presentation.marker_categories) || {});
    const order = [
      ...configuredOrder,
      ...Object.keys(DEFAULT_MARKER_CATEGORIES).filter((cls) => !configuredOrder.includes(cls)),
    ];
    return order
      .filter((cls) => counts[cls])
      .map((cls) => {
        const meta = markerCategoryMeta(cls, presentation);
        return `${counts[cls]} ${counts[cls] === 1 ? meta.singular : meta.plural}`;
      })
      .join(" · ");
  };

  const playerSummaryLabel = (summary) => {
    if (!summary) return "";
    const champion = String(summary.champion_name || "").trim();
    if (!champion) return "";
    const kda = playerSummaryKda(summary);
    if (!kda) return "";
    return `${champion} | ${kda}`;
  };

  const playerSummaryKda = (summary) => {
    if (!summary) return "";
    const stat = (value) => {
      const n = Number(value);
      return Number.isFinite(n) && n >= 0 ? Math.floor(n) : 0;
    };
    return `${stat(summary.kills)}/${stat(summary.deaths)}/${stat(summary.assists)}`;
  };

  const playerSummaryKdaRatio = (summary) => {
    if (!summary) return "";
    const stat = (value) => {
      const n = Number(value);
      return Number.isFinite(n) && n >= 0 ? Math.floor(n) : 0;
    };
    const kills = stat(summary.kills);
    const deaths = stat(summary.deaths);
    const assists = stat(summary.assists);
    const impact = kills + assists;
    if (deaths === 0 && impact > 0) return "Perfect KDA";
    const ratio = deaths === 0 ? 0 : impact / deaths;
    return `${ratio.toFixed(2)} KDA`;
  };

  const summaryStat = (value) => {
    const n = Number(value);
    return Number.isFinite(n) && n >= 0 ? String(Math.floor(n)) : "";
  };

  const playerSummaryValue = (summary, source) => {
    if (!summary || typeof source !== "string" || !source.startsWith("player_summary.")) {
      return "";
    }
    const key = source.slice("player_summary.".length);
    if (!/^[a-z0-9_]+$/i.test(key)) return "";
    const value = summary[key];
    if (typeof value === "string") return value.trim();
    if (typeof value === "number") return summaryStat(value);
    return "";
  };

  const metadataAssetKey = (value) => String(value || "")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");

  const dataDragonLookupKey = (value) => String(value || "")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "");

  const dataDragonChampionKey = (value, aliases = {}) => {
    const raw = String(value || "").trim();
    if (!raw) return "";
    const lookup = dataDragonLookupKey(raw);
    if (aliases && typeof aliases === "object") {
      for (const [alias, key] of Object.entries(aliases)) {
        const resolved = String(key || "").trim();
        if (dataDragonLookupKey(alias) === lookup && /^[A-Za-z0-9]+$/.test(resolved)) {
          return resolved;
        }
      }
    }
    return (raw.match(/[A-Za-z0-9]+/g) || [])
      .map((part) => part ? `${part[0].toUpperCase()}${part.slice(1)}` : "")
      .join("");
  };

  const dataDragonVersion = (options) => {
    const version = options
      && options.data_dragon
      && typeof options.data_dragon.version === "string"
      ? options.data_dragon.version.trim()
      : "";
    return /^\d+\.\d+\.\d+$/.test(version) ? version : "";
  };

  const dataDragonAsset = (segment, assetKey, options, keyPattern) => {
    const version = dataDragonVersion(options);
    const safeSegment = String(segment || "").trim();
    const safeKey = String(assetKey || "").trim();
    if (!version || !/^[a-z]+$/.test(safeSegment) || !keyPattern.test(safeKey)) return "";
    return resolveImageRef(
      `https://ddragon.leagueoflegends.com/cdn/${version}/img/${safeSegment}/${safeKey}.png`,
      {
        sink: "img",
        allowLocalAsset: false,
        allowDataUrl: false,
        allowedHosts: ["ddragon.leagueoflegends.com"],
        proxyUrl: options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined,
      },
    );
  };

  const playerSummaryArray = (summary, source, fallbackKey) => {
    if (!summary) return [];
    const key = typeof source === "string" && source.startsWith("player_summary.")
      ? source.slice("player_summary.".length)
      : fallbackKey;
    if (!/^[a-z0-9_]+$/i.test(key)) return [];
    return Array.isArray(summary[key]) ? summary[key] : [];
  };

  // Hextech Flashtraption replaces Flash and has no Data Dragon spell art, so
  // map Hexflash names/keys onto SummonerFlash for both fresh and legacy sidecars.
  const summonerSpellAssetKey = (name, assetKey) => {
    const key = String(assetKey || "").trim();
    if (key.startsWith("SummonerFlash")) return "SummonerFlash";
    const lookup = dataDragonLookupKey(name);
    if (lookup === "flash" || lookup === "hexflash" || lookup === "hextechflashtraption") {
      return "SummonerFlash";
    }
    return key;
  };

  const comboAt = (inputs, time) => {
    let lo = 0, hi = inputs.length;
    while (lo < hi) { const m = (lo + hi) >>> 1; if (inputs[m].t_s <= time) lo = m + 1; else hi = m; }
    if (!lo || time >= inputs[lo - 1].t_s + 2) return [];
    let start = lo - 1;
    while (start > 0 && lo - start < 6 && inputs[start].t_s < inputs[start - 1].t_s + 2) start--;
    return inputs.slice(start, lo);
  };

  const CAST_BLOCK_S = 12;
  const comboCastBlock = t => Math.floor(Math.max(0, t) / CAST_BLOCK_S);

  const comboCastWindow = (inputs, current, duration, lookback = .5) =>
    [current, current - 1, current + 1].filter(block => {
      const start = block * CAST_BLOCK_S;
      const lb = Math.max(.6, lookback + .05);
      if (block < 0 || (duration > 0 && start >= duration)) return false;
      let lo = 0, hi = inputs.length;
      while (lo < hi) { const m = (lo + hi) >>> 1; if (inputs[m].t_s < start - lb) lo = m + 1; else hi = m; }
      return lo < inputs.length && inputs[lo].t_s < start + CAST_BLOCK_S + .05;
    });

  const comboTile = (input, summary, spells, options) => {
    const action = input.action, item = action === "item", summoner = action === "d" || action === "f";
    const slotLabel = item ? "1235674"[input.slot] : action.toUpperCase(), label = input.binding || slotLabel;
    const pair = summary?.summoner_spells, spell = summoner && pair?.length === 2 ? pair[action === "d" ? 0 : 1] : null;
    const champ = dataDragonLookupKey(summary?.champion_name);
    const mega = champ === "gnar" && input.mega === true, recast = champ === "leesin" && input.recast === true;
    const stage = champ === "aatrox" && action === "q" && (input.stage === 2 || input.stage === 3) ? input.stage : 0;
    if (stage || ((mega || recast) && ["q", "w", "e"].includes(action))) {
      const key = stage ? "aatrox_q" + stage : mega ? "gnarbig_" + action : "leesin" + action + "2";
      const asset = typeof options?.proxyUrl === "function" ? resolveImageRef(
        `https://raw.communitydragon.org/latest/game/assets/characters/${champ}/hud/icons2d/${key}.png`,
        {sink: "img", allowedHosts: ["raw.communitydragon.org"], proxyUrl: options.proxyUrl},
      ) : "";
      return {key, label, slotLabel, asset, item, summoner, mega, recast, stage};
    }
    const key = item ? String(input.id) : summoner ? summonerSpellAssetKey(spell?.name, spell?.asset_key) : spells[champ]?.["qwer".indexOf(action)] || "";
    const asset = item ? dataDragonAsset("item", key, options, /^[0-9]+$/)
      : dataDragonAsset("spell", key, options, summoner ? /^Summoner[A-Za-z0-9]+$/ : /^[A-Za-z0-9_]+$/);
    return {key, label, slotLabel, asset, item, summoner, name: spell?.name || ""};
  };

  const summaryIconItem = (entry, type, field, options) => {
    if (!entry || typeof entry !== "object") return null;
    const provider = String(field.asset_provider || "").trim();
    if (type === "summoner_spells") {
      const value = String(entry.name || entry.display_name || "").trim();
      const assetKey = summonerSpellAssetKey(value, entry.asset_key);
      if (!value && !assetKey) return null;
      const item = { value: value || assetKey, assetKey };
      if (provider === "riot_data_dragon_summoner_spell") {
        const asset = dataDragonAsset("spell", assetKey, options, /^Summoner[A-Za-z0-9]+$/);
        if (asset) item.asset = asset;
      }
      return item;
    }
    if (type === "item_build") {
      const id = Number(entry.id);
      const assetKey = Number.isFinite(id) && id > 0 ? String(Math.floor(id)) : "";
      const value = String(entry.name || assetKey || "").trim();
      if (!assetKey || !value) return null;
      const item = { value, assetKey };
      if (provider === "riot_data_dragon_item") {
        const asset = dataDragonAsset("item", assetKey, options, /^[0-9]+$/);
        if (asset) item.asset = asset;
      }
      return item;
    }
    return null;
  };

  const playerSummaryFields = (summary, fields = [], options = {}) => {
    if (!summary || !Array.isArray(fields)) return [];
    const out = [];
    for (const field of fields) {
      if (!field || typeof field !== "object") continue;
      const type = String(field.type || "stat");
      const label = String(field.label || "").trim();
      if (type === "portrait") {
        const value = playerSummaryValue(summary, field.source || "player_summary.champion_name");
        if (value) {
          const assetKey = field.asset_key_format === "data_dragon_champion"
            ? dataDragonChampionKey(value, field.asset_aliases)
            : metadataAssetKey(value);
          const formatted = { type, label, value, assetKey };
          if (typeof field.asset_template === "string" && field.asset_template.includes("{assetKey}")) {
            const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
            const resolvedTemplate = resolveImageRef(
              field.asset_template.replaceAll("{assetKey}", assetKey),
              { sink: "img", proxyUrl },
            );
            if (resolvedTemplate) formatted.asset = resolvedTemplate;
          } else if (field.asset_provider === "riot_data_dragon_champion_square") {
            const asset = dataDragonAsset("champion", assetKey, options, /^[A-Za-z0-9]+$/);
            if (asset) formatted.asset = asset;
          }
          out.push(formatted);
        }
      } else if (type === "champion") {
        const value = playerSummaryValue(summary, field.source || "player_summary.champion_name");
        if (value) out.push({ type, label, value });
      } else if (type === "kda") {
        const kills = summaryStat(summary.kills);
        const deaths = summaryStat(summary.deaths);
        const assists = summaryStat(summary.assists);
        if (kills || deaths || assists) {
          const formatted = { type, label, value: `${kills || "0"}/${deaths || "0"}/${assists || "0"}` };
          if (field.secondary === "kda_ratio") {
            const secondary = playerSummaryKdaRatio(summary);
            if (secondary) formatted.secondary = secondary;
          }
          out.push(formatted);
        }
      } else if (type === "summoner_spells" || type === "item_build") {
        const fallbackKey = type === "summoner_spells" ? "summoner_spells" : "items";
        const maxItems = Number(field.max_items);
        const limit = Number.isFinite(maxItems) && maxItems > 0 ? Math.floor(maxItems) : 8;
        const items = playerSummaryArray(summary, field.source, fallbackKey)
          .slice(0, limit)
          .map((entry) => summaryIconItem(entry, type, field, options))
          .filter(Boolean);
        if (items.length) out.push({ type, label, items });
      } else if (type === "stat") {
        const value = playerSummaryValue(summary, field.source);
        if (value) out.push({ type, label, value });
      }
    }
    return out;
  };

  const galleryCardIcon = (summary, iconConfig, options = {}) => {
    if (!iconConfig || typeof iconConfig !== "object") return null;
    const type = String(iconConfig.type || "").trim();
    if (type === "asset") {
      const rawUrl = String(iconConfig.src || iconConfig.url || "").trim();
      const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
      const url = resolveImageRef(rawUrl, { sink: "img", proxyUrl });
      if (!url) return null;
      const label = String(iconConfig.label || "").trim();
      return { type, url, label };
    }
    if (type === "portrait" || type === "player_summary_portrait") {
      const field = { ...iconConfig, type: "portrait" };
      const [portrait] = playerSummaryFields(summary, [field], options);
      if (!portrait || !portrait.asset) return null;
      return {
        type: "portrait",
        url: portrait.asset,
        label: portrait.value || portrait.label || "",
      };
    }
    return null;
  };

  const playerSummaryCsPerMin = (summary, label = "CS/min") => {
    if (!summary) return "";
    const creepScore = Number(summary.creep_score);
    const gameTimeS = Number(summary.game_time_s);
    if (!Number.isFinite(creepScore) || creepScore < 0) return "";
    if (!Number.isFinite(gameTimeS) || gameTimeS <= 0) return "";
    const value = creepScore / (gameTimeS / 60);
    if (!Number.isFinite(value)) return "";
    const suffix = String(label || "CS/min").trim() || "CS/min";
    return `${value.toFixed(1)} ${suffix}`;
  };

  const playerSummaryStatsLabel = (summary, formatConfig) => {
    if (!summary || !formatConfig || typeof formatConfig !== "object") return "";
    if (formatConfig.type !== "player_summary_stats") return "";
    const stats = Array.isArray(formatConfig.stats) ? formatConfig.stats : [];
    const parts = [];
    for (const statConfig of stats) {
      if (!statConfig || typeof statConfig !== "object") continue;
      const type = String(statConfig.type || "").trim();
      if (type === "kda") {
        const kda = playerSummaryKda(summary);
        if (kda) parts.push(kda);
      } else if (type === "cs_per_min") {
        const csPerMin = playerSummaryCsPerMin(summary, statConfig.label);
        if (csPerMin) parts.push(csPerMin);
      }
    }
    const separator = typeof formatConfig.separator === "string" && formatConfig.separator
      ? formatConfig.separator
      : " | ";
    return parts.join(separator);
  };

  // Explicit legacy host adapter translating League (`player_summary`) and osu!
  // (`plays`) sidecars into the canonical gallery card descriptor consumed by
  // `resolveGalleryCard`. Keeps legacy field inspection isolated to one boundary.
  const adaptLegacyGalleryCard = (clip, kind, fallback, clipDisplayTitle, presentation, options) => {
    const gallery = presentation && presentation.gallery && typeof presentation.gallery === "object"
      ? presentation.gallery
      : {};
    const card = gallery.card && typeof gallery.card === "object" ? gallery.card : {};
    const markers = clip && clip.markers && typeof clip.markers === "object" ? clip.markers : {};
    const summary = markers.player_summary || null;
    const plays = Array.isArray(markers.plays) ? markers.plays : [];
    const summaryLabel = gallery.summary === "player_summary_kda"
      ? playerSummaryLabel(summary)
      : (gallery.summary === "osu_set_plays" ? playSummary(plays) : "");
    const detailSummaryLabel = gallery.summary === "osu_set_plays" ? playResultSummary(plays) : summaryLabel;
    const cardSummaryLabel = playerSummaryStatsLabel(summary, card.title_format) || summaryLabel;
    const legacyTitlePolicy = gallery.full_session_title === "summary" ? "summary_for_full_session" : "clip";
    const titlePolicy = typeof card.title === "string" && card.title.trim()
      ? card.title.trim()
      : legacyTitlePolicy;
    // A trim cut from a full session carries that session's whole-match summary
    // verbatim, so it reads like its source ("Ezreal · 12/9/11"). Trims of a
    // replay keep the replay's clip title. The export names trims
    // `<source stem>_trim_<start>_<end>`, which is the only source record.
    const trimmedFromSession = kind === "trim" && /^session_.*_trim_/.test(String(clip && clip.name || ""));
    const usesClipTitle = titlePolicy === "clip" || (titlePolicy === "osu_session_summary" && kind !== "session");
    const usesSummaryTitle = Boolean(
      cardSummaryLabel
      && (
        titlePolicy === "summary"
        || (titlePolicy === "summary_for_full_session" && (kind === "session" || trimmedFromSession))
        || (titlePolicy === "osu_session_summary" && kind === "session")
      ),
    );
    const clipTitle = usesClipTitle && clipDisplayTitle ? clipDisplayTitle : fallback;
    const icon = galleryCardIcon(summary, card.icon, options) || null;
    return {
      hasLegacySummary: Boolean(summaryLabel),
      title: usesSummaryTitle ? cardSummaryLabel : clipTitle,
      titleSource: usesSummaryTitle ? "summary" : "clip",
      subtitle: "",
      stats: cardSummaryLabel ? [cardSummaryLabel] : [],
      facets: [],
      summary: detailSummaryLabel,
      icon,
      searchText: [
        summary && summary.champion_name ? String(summary.champion_name) : "",
        summaryLabel,
        detailSummaryLabel,
      ].filter(Boolean).join(" "),
      partial: false,
    };
  };

  const resolveGalleryCard = (clip, kind = "", fallbackTitle = "", presentation = null, options = {}) => {
    const fallback = String(fallbackTitle || "").trim();
    const clipName = clip && typeof clip.name === "string" ? clip.name.trim() : "";
    const customTitle = clip && typeof clip.title === "string" ? clip.title.trim() : "";
    const clipDisplayTitle = customTitle || clipName.replace(/\.(mp4|mov|mkv|webm)$/i, "").trim() || clipName;
    const reviewEnabled = !options || options.reviewEnabled !== false;

    if (!reviewEnabled) {
      return {
        title: customTitle || fallback || clipDisplayTitle,
        titleSource: "clip",
        subtitle: "",
        stats: [],
        facets: [],
        summary: "",
        icon: null,
        searchText: "",
        partial: false,
      };
    }

    const legacy = adaptLegacyGalleryCard(clip, kind, fallback, clipDisplayTitle, presentation, options);
    const pluginPreview = !legacy.hasLegacySummary && clip && clip.plugin_summary
      ? pluginSummaryCardPreview(clip, options)
      : null;

    if (pluginPreview) {
      const usePluginTitle = Boolean(pluginPreview.title && !customTitle);
      const out = {
        title: usePluginTitle ? pluginPreview.title : legacy.title,
        titleSource: usePluginTitle ? "summary" : "clip",
        subtitle: pluginPreview.subtitle || "",
        stats: pluginPreview.stats || [],
        facets: pluginPreview.facets || [],
        summary: pluginPreview.summary || "",
        icon: legacy.icon || pluginPreview.icon || null,
        searchText: pluginPreview.searchText || "",
        partial: Boolean(pluginPreview.partial),
      };
      return out;
    }

    const out = {
      title: legacy.title,
      titleSource: legacy.titleSource,
      subtitle: legacy.subtitle,
      stats: legacy.stats,
      facets: legacy.facets,
      summary: legacy.summary,
      searchText: legacy.searchText,
      partial: false,
    };
    if (legacy.icon) out.icon = legacy.icon;
    return out;
  };

  const galleryCardPreview = (clip, kind = "", fallbackTitle = "", presentation = null, options = {}) => {
    const resolved = resolveGalleryCard(clip, kind, fallbackTitle, presentation, options);
    const out = {
      title: resolved.title,
      titleSource: resolved.titleSource,
      summary: resolved.summary,
    };
    if (resolved.icon) out.icon = resolved.icon;
    if (clip && clip.plugin_summary && !resolved.hasLegacySummary) {
      out.partial = resolved.partial;
      out.facets = resolved.facets;
    }
    return out;
  };

  // --- Plugin status replay & declarative plugin_data v1 helpers ---

  const createPluginStatusState = () => ({
    revision: -1,
    plugin_id: null,
    state: "idle",
    diagnostic: null,
    worker_missing_or_blocked: false,
    breaker_tripped: false,
    partial_saves: false,
  });

  const applyPluginStatusSnapshot = (current, snapshot) => {
    const base = current && typeof current === "object" ? current : createPluginStatusState();
    if (!snapshot || typeof snapshot !== "object") {
      return { accepted: false, cleared: false, state: base };
    }
    const rev = Number(snapshot.revision);
    if (!Number.isFinite(rev) || rev <= Number(base.revision)) {
      return { accepted: false, cleared: false, state: base };
    }
    const rawState = typeof snapshot.state === "string" ? snapshot.state : "idle";
    const pluginId = typeof snapshot.plugin_id === "string" && snapshot.plugin_id.trim()
      ? snapshot.plugin_id.trim()
      : null;
    if (rawState === "idle" || !pluginId) {
      return {
        accepted: true,
        cleared: true,
        state: {
          revision: rev,
          plugin_id: null,
          state: "idle",
          diagnostic: null,
          worker_missing_or_blocked: false,
          breaker_tripped: false,
          partial_saves: false,
        },
      };
    }
    return {
      accepted: true,
      cleared: false,
      state: {
        revision: rev,
        plugin_id: pluginId,
        state: rawState,
        diagnostic: typeof snapshot.diagnostic === "string" && snapshot.diagnostic.trim()
          ? snapshot.diagnostic.trim()
          : null,
        worker_missing_or_blocked: Boolean(snapshot.worker_missing_or_blocked),
        breaker_tripped: Boolean(snapshot.breaker_tripped),
        partial_saves: Boolean(snapshot.partial_saves),
      },
    };
  };

  const safeExternalHttpsUrl = (raw) => {
    if (typeof raw !== "string") return "";
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > 2048 || !trimmed.startsWith("https://")) return "";
    if (/[\u0000-\u0020\u007f\\"'<>]/.test(trimmed)) return "";
    const rest = trimmed.slice("https://".length);
    const authEnd = rest.search(/[/?#]/);
    const authority = authEnd === -1 ? rest : rest.slice(0, authEnd);
    if (!authority || authority.includes("@")) return "";
    const colon = authority.lastIndexOf(":");
    const host = colon > 0 && !authority.endsWith("]") ? authority.slice(0, colon) : authority;
    if (!host || host.startsWith(".") || host.endsWith(".") || host.includes("..")) return "";
    if (!/^[a-z0-9.-]+$/i.test(host)) return "";
    return trimmed;
  };

  const httpsUrlHost = (url) => {
    const rest = url.slice("https://".length);
    const authEnd = rest.search(/[/?#]/);
    const authority = authEnd === -1 ? rest : rest.slice(0, authEnd);
    const colon = authority.lastIndexOf(":");
    const host = colon > 0 && !authority.endsWith("]") ? authority.slice(0, colon) : authority;
    return host.toLowerCase();
  };

  const IMAGE_PROXY_ORIGIN = globalThis.cliplineElectron
    ? "clipline-img://localhost" : "http://clipline-img.localhost";
  const IMAGE_PROXY_PREFIX = `${IMAGE_PROXY_ORIGIN}/img?`;
  const NATIVE_IMAGE_SCOPES = new Set(["league_of_legends", "osu"]);

  const normalizeImageScope = (scope) => {
    if (typeof scope !== "string") return "";
    const trimmed = scope.trim().toLowerCase();
    if (!trimmed) return "";
    return /^[a-z0-9][a-z0-9_-]{0,63}$/.test(trimmed) ? trimmed : "";
  };

  const isHostImageProxyUrl = (raw) => {
    if (typeof raw !== "string") return false;
    const trimmed = raw.trim();
    return trimmed.startsWith(IMAGE_PROXY_PREFIX)
      && trimmed.length <= 4096
      && !/[\u0000-\u0020\u007f\\"'<>]/.test(trimmed);
  };

  const imageProxyUrl = (url, mode, scope) => {
    if (mode !== "cache" && mode !== "fetch") return "";
    const normalizedScope = normalizeImageScope(scope);
    if (!normalizedScope) return "";
    const safeUrl = safeExternalHttpsUrl(url);
    if (!safeUrl) return "";
    return `${IMAGE_PROXY_PREFIX}scope=${encodeURIComponent(normalizedScope)}&mode=${mode}&url=${encodeURIComponent(safeUrl)}`;
  };

  const isInstalledImageProducer = (scope, installedPlugins = []) => {
    const normalizedScope = normalizeImageScope(scope);
    if (!normalizedScope) return false;
    if (NATIVE_IMAGE_SCOPES.has(normalizedScope)) return true;
    if (!Array.isArray(installedPlugins)) return false;
    return installedPlugins.some((entry) => {
      if (typeof entry === "string") return normalizeImageScope(entry) === normalizedScope;
      return Boolean(entry && typeof entry === "object" && normalizeImageScope(entry.id) === normalizedScope);
    });
  };

  const clipImageScope = (clip) => {
    if (!clip || typeof clip !== "object") return "";
    const v1Id = clip.plugin_data_v1 && typeof clip.plugin_data_v1.producer_id === "string"
      ? clip.plugin_data_v1.producer_id
      : "";
    if (v1Id) return normalizeImageScope(v1Id);
    const summaryId = clip.plugin_summary && typeof clip.plugin_summary.producer_id === "string"
      ? clip.plugin_summary.producer_id
      : "";
    if (summaryId) return normalizeImageScope(summaryId);
    const gameId = clip.game && typeof clip.game.id === "string" ? clip.game.id : "";
    if (gameId) return normalizeImageScope(gameId);
    if (clip.markers && typeof clip.markers === "object") {
      if (Array.isArray(clip.markers.plays) && clip.markers.plays.length) return "osu";
      if (clip.markers.player_summary) return "league_of_legends";
    }
    return "";
  };

  const clipImageProxyMode = (clip, surface, installedPlugins = []) => {
    const scope = clipImageScope(clip);
    if (!scope) return "cache";
    if (surface === "gallery") return "cache";
    return isInstalledImageProducer(scope, installedPlugins) ? "fetch" : "cache";
  };

  const clipImageProxy = (clip, surface, installedPlugins = []) => {
    const scope = clipImageScope(clip);
    if (!scope) return () => "";
    const mode = clipImageProxyMode(clip, surface, installedPlugins);
    return (url) => imageProxyUrl(url, mode, scope);
  };

  /**
   * Sink-typed validator and M4 proxy seam for host-sanitized image references
   * and scoped first-party CDN builders.
   *
   * Rust (`plugin_assets.rs` / `library/scan.rs`) remains the authoritative trust
   * boundary for plugin `asset:` resolution and per-producer remote-origin checks;
   * this function enforces JS sink safety (never placing raw cross-origin `https://`
   * into CSS masks without a host proxy, rejecting raw `asset:` / `svg` / spoofed
   * proxy URLs / unsafe schemes / traversal).
   */
  const resolveImageRef = (raw, options = {}) => {
    if (typeof raw !== "string") return "";
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > 2 * 1024 * 1024) return "";
    const sink = options && options.sink === "mask" ? "mask" : "img";
    const hasProxy = Boolean(options && typeof options.proxyUrl === "function");
    const allowLocalAsset = !options || options.allowLocalAsset !== false;
    const allowDataUrl = !options || options.allowDataUrl !== false;
    const allowRemote = options && Object.prototype.hasOwnProperty.call(options, "allowRemote")
      ? Boolean(options.allowRemote) && (sink !== "mask" || hasProxy)
      : (sink !== "mask" || hasProxy);

    if (
      allowLocalAsset
      && !trimmed.includes("..")
      && /^assets\/(?:[a-z0-9][a-z0-9_-]*\/)*[a-z0-9][a-z0-9_-]*\.(?:png|webp|jpg|jpeg)$/i.test(trimmed)
    ) {
      return trimmed;
    }

    if (
      allowDataUrl
      && /^data:image\/(?:png|webp);base64,(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(trimmed)
      && trimmed.length - (trimmed.indexOf(",") + 1) >= 4
    ) {
      return trimmed;
    }

    if (!allowRemote) return "";
    const safeUrl = safeExternalHttpsUrl(trimmed);
    if (!safeUrl) return "";
    if (options && Array.isArray(options.allowedHosts)) {
      const host = httpsUrlHost(safeUrl);
      const allowed = options.allowedHosts.some(
        (entry) => String(entry || "").trim().toLowerCase() === host,
      );
      if (!allowed) return "";
    }
    if (hasProxy) {
      const proxied = options.proxyUrl(safeUrl);
      return isHostImageProxyUrl(proxied) ? proxied.trim() : "";
    }
    return safeUrl;
  };

  const safePluginImageUrl = (raw, options = {}) => resolveImageRef(raw, {
    ...(options && typeof options === "object" ? options : {}),
    allowLocalAsset: false,
  });

  const pluginSummaryCardPreview = (clip, options = {}) => {
    const ps = clip && clip.plugin_summary && typeof clip.plugin_summary === "object"
      ? clip.plugin_summary
      : null;
    if (!ps) return null;
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    const card = ps.card && typeof ps.card === "object" ? ps.card : null;
    const title = card && typeof card.title === "string" ? card.title.trim() : "";
    const subtitle = card && typeof card.subtitle === "string" ? card.subtitle.trim() : "";
    const stats = card && Array.isArray(card.stats)
      ? card.stats
        .filter((s) => s && typeof s.label === "string" && typeof s.value === "string")
        .map((s) => `${s.label}: ${s.value}`)
      : [];
    const facets = Array.isArray(ps.facets)
      ? ps.facets
        .filter((f) => f && typeof f.value_label === "string" && f.value_label.trim())
        .map((f) => ({
          key: String(f.key || ""),
          label: String(f.label || ""),
          value: String(f.value || ""),
          valueLabel: f.value_label.trim(),
        }))
      : [];
    const summaryParts = [];
    if (subtitle) summaryParts.push(subtitle);
    else if (stats.length) summaryParts.push(stats.slice(0, 2).join(" · "));
    else if (ps.marker_count > 0 || ps.interval_count > 0) {
      const counts = [];
      if (ps.marker_count > 0) counts.push(`${ps.marker_count} ${ps.marker_count === 1 ? "event" : "events"}`);
      if (ps.interval_count > 0) counts.push(`${ps.interval_count} ${ps.interval_count === 1 ? "round" : "rounds"}`);
      summaryParts.push(counts.join(" · "));
    }
    if (ps.partial) summaryParts.push("Partial data");
    const iconUrl = card ? safePluginImageUrl(card.icon_ref, { sink: "img", proxyUrl }) : "";
    const searchText = card && typeof card.search_text === "string" ? card.search_text.trim() : "";
    return {
      title,
      subtitle,
      stats,
      searchText,
      summary: summaryParts.join(" · "),
      icon: iconUrl ? { type: "game", url: iconUrl, label: ps.game_name || "" } : null,
      facets,
      partial: Boolean(ps.partial),
      markerCount: Number(ps.marker_count) || 0,
      intervalCount: Number(ps.interval_count) || 0,
    };
  };

  const pluginReviewMarkers = (pluginDataV1, options = {}) => {
    if (!pluginDataV1 || typeof pluginDataV1 !== "object" || !Array.isArray(pluginDataV1.markers)) {
      return [];
    }
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    const kinds = pluginDataV1.kinds && typeof pluginDataV1.kinds === "object" ? pluginDataV1.kinds : {};
    const out = [];
    for (const m of pluginDataV1.markers) {
      if (!Number.isFinite(markerTimeS(m))) continue;
      const kindId = String(m.kind || "info");
      const kindDef = ownObjectValue(kinds, kindId) || {};
      const category = typeof kindDef.category === "string" && ownObjectValue(DEFAULT_MARKER_CATEGORIES, kindDef.category)
        ? kindDef.category
        : "info";
      const catDef = ownObjectValue(DEFAULT_MARKER_CATEGORIES, category) || DEFAULT_MARKER_CATEGORIES.info;
      const icon = safePluginImageUrl(kindDef.icon_ref, { sink: proxyUrl ? "mask" : "img", proxyUrl });
      const glyph = (typeof kindDef.glyph === "string" && kindDef.glyph.trim()) || catDef.glyph || "•";
      const label = (typeof m.label_override === "string" && m.label_override.trim())
        || (typeof kindDef.label === "string" && kindDef.label.trim())
        || kindId;
      out.push({
        id: String(m.id || ""),
        t_s: m.t_s,
        kind: kindId,
        category,
        label,
        glyph,
        icon,
        actor: typeof m.actor === "string" ? m.actor : "",
        victim: typeof m.target === "string" ? m.target : "",
        imageKey: typeof m.image_key === "string" ? m.image_key : "",
        targetImageKey: typeof m.target_image_key === "string" ? m.target_image_key : "",
        badges: Array.isArray(m.badges) ? m.badges.filter((b) => typeof b === "string") : [],
        allegiance: typeof m.allegiance === "string" ? m.allegiance : "neutral",
        involves_local_player: Boolean(m.involves_local_player),
        pluginMarker: true,
      });
    }
    out.sort((a, b) => a.t_s - b.t_s);
    return out;
  };

  const pluginMarkerSublabel = (marker) => {
    if (!marker || !marker.pluginMarker || marker.kind !== "round_start") return "";
    const match = typeof marker.label === "string"
      ? marker.label.trim().match(/^Round\s+(\d+)$/i)
      : null;
    return match ? match[1] : "";
  };

  const pluginReviewIntervals = (pluginDataV1, duration = 0, options = {}) => {
    if (!pluginDataV1 || typeof pluginDataV1 !== "object" || !Array.isArray(pluginDataV1.intervals)) {
      return [];
    }
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    const dur = Number(duration);
    const hasDur = Number.isFinite(dur) && dur > 0;
    const out = [];
    for (const iv of pluginDataV1.intervals) {
      if (!iv || !Number.isFinite(Number(iv.t_start_s))) continue;
      const start = Math.max(0, Number(iv.t_start_s));
      const rawEnd = iv.t_end_s != null && iv.t_end_s !== "" ? Number(iv.t_end_s) : NaN;
      const clampedEnd = Number.isFinite(rawEnd)
        ? Math.max(start, hasDur ? Math.min(dur, rawEnd) : rawEnd)
        : start;
      const hasEnd = Number.isFinite(rawEnd) && clampedEnd > start;
      const end = hasEnd ? clampedEnd : start;
      const title = typeof iv.title === "string" && iv.title.trim() ? iv.title.trim() : "Interval";
      const subtitle = typeof iv.subtitle === "string" ? iv.subtitle.trim() : "";
      const badges = Array.isArray(iv.badges) ? iv.badges.filter((b) => typeof b === "string" && b.trim()) : [];
      const stats = Array.isArray(iv.stats)
        ? iv.stats.filter((s) => s && typeof s.label === "string" && typeof s.value === "string")
        : [];
      const detailsParts = [];
      if (subtitle) detailsParts.push(subtitle);
      if (badges.length) detailsParts.push(badges.join(" · "));
      if (iv.estimated) detailsParts.push("estimated");
      out.push({
        id: String(iv.id || ""),
        start,
        end,
        hasEnd,
        title,
        subtitle,
        details: detailsParts.join(" · "),
        imageUrl: safePluginImageUrl(iv.image_ref, { sink: "img", proxyUrl }),
        url: safeExternalHttpsUrl(iv.url),
        badges,
        stats,
        estimated: Boolean(iv.estimated),
        exportable: Boolean(iv.exportable),
        incomplete: Boolean(iv.estimated),
        play: { passed: true },
        pluginInterval: true,
      });
    }
    out.sort((a, b) => a.start - b.start);
    return out;
  };

  const pluginMetadataFields = (pluginDataV1, options = {}) => {
    if (!pluginDataV1 || typeof pluginDataV1 !== "object") return [];
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    const fields = [];
    if (pluginDataV1.partial) {
      fields.push({
        type: "partial_notice",
        label: "Partial data",
        value: "Some game events may be missing from this clip.",
      });
    }
    const groups = Array.isArray(pluginDataV1.metadata_groups) ? pluginDataV1.metadata_groups : [];
    for (const g of groups) {
      if (!g || typeof g !== "object") continue;
      if (g.kind === "portrait") {
        fields.push({
          type: "portrait",
          value: String(g.title || ""),
          secondary: typeof g.subtitle === "string" ? g.subtitle : "",
          asset: safePluginImageUrl(g.image_ref, { sink: "img", proxyUrl }),
        });
        for (const s of Array.isArray(g.stats) ? g.stats : []) {
          if (s && typeof s.label === "string" && typeof s.value === "string") {
            fields.push({ type: "stat", label: s.label, value: s.value });
          }
        }
      } else if (g.kind === "icon_strip") {
        const items = (Array.isArray(g.items) ? g.items : []).map((it) => ({
          value: String((it && it.label) || ""),
          asset: safePluginImageUrl(it && it.icon_ref, { sink: "img", proxyUrl }),
          assetKey: String((it && it.value) || ""),
        }));
        if (items.length) {
          fields.push({ type: "item_build", label: String(g.title || ""), items });
        }
      } else if (g.kind === "stats" || g.kind === "key_values") {
        const entries = Array.isArray(g.stats) ? g.stats : (Array.isArray(g.entries) ? g.entries : []);
        for (const entry of entries) {
          if (entry && typeof entry.label === "string" && typeof entry.value === "string") {
            fields.push({ type: "stat", label: entry.label, value: entry.value });
          }
        }
      }
    }
    return fields;
  };

  const adaptLegacyMetadataGroups = (summary, metadataPanel, options = {}) => {
    if (!summary || !metadataPanel || !metadataPanel.enabled || !Array.isArray(metadataPanel.fields)) {
      return [];
    }
    const rawFields = playerSummaryFields(summary, metadataPanel.fields, options);
    const groups = [];
    for (const field of rawFields) {
      if (!field || typeof field !== "object") continue;
      if (field.type === "portrait") {
        groups.push({
          type: "portrait",
          label: field.label || "",
          value: field.value || "",
          secondary: "",
          asset: field.asset || "",
          assetKey: field.assetKey || "",
        });
      } else if (field.type === "summoner_spells" || field.type === "item_build") {
        const defaultLayout = field.type === "summoner_spells" ? "stack" : "row";
        const layout = field.layout === "stack" || field.layout === "row"
          ? field.layout
          : defaultLayout;
        if (Array.isArray(field.items) && field.items.length) {
          groups.push({
            type: "icon_strip",
            layout,
            label: field.label || "",
            items: field.items,
          });
        }
      } else if (field.type === "kda" || field.type === "champion" || field.type === "stat") {
        const item = { label: field.label || "", value: field.value || "" };
        if (field.secondary) item.secondary = field.secondary;
        groups.push({ type: "stats", items: [item] });
      }
    }
    return groups;
  };

  const resolveMetadataGroups = (clip, presentation = null, options = {}) => {
    if (!clip || (options && options.groupMode) || (options && options.reviewEnabled === false)) {
      return [];
    }
    const pluginDataV1 = clip.plugin_data_v1 && typeof clip.plugin_data_v1 === "object"
      ? clip.plugin_data_v1
      : null;
    if (
      pluginDataV1
      && (pluginDataV1.partial
        || (Array.isArray(pluginDataV1.metadata_groups) && pluginDataV1.metadata_groups.length))
    ) {
      const groups = [];
      if (pluginDataV1.partial) {
        groups.push({
          type: "partial_notice",
          label: "Partial data",
          value: "Some game events may be missing from this clip.",
        });
      }
      const rawGroups = Array.isArray(pluginDataV1.metadata_groups) ? pluginDataV1.metadata_groups : [];
      for (const g of rawGroups) {
        if (!g || typeof g !== "object") continue;
        if (g.kind === "portrait") {
          const title = String(g.title || "").trim();
          const secondary = typeof g.subtitle === "string" ? g.subtitle.trim() : "";
          const asset = safePluginImageUrl(g.image_ref, options);
          if (title || secondary || asset) {
            groups.push({
              type: "portrait",
              label: title,
              value: title,
              secondary,
              asset,
              assetKey: "",
            });
          }
          const stats = (Array.isArray(g.stats) ? g.stats : [])
            .filter((s) => s && typeof s.label === "string" && typeof s.value === "string")
            .map((s) => ({ label: s.label, value: s.value }));
          if (stats.length) {
            groups.push({ type: "stats", items: stats });
          }
        } else if (g.kind === "icon_strip") {
          const items = (Array.isArray(g.items) ? g.items : []).map((it) => ({
            value: String((it && it.label) || ""),
            asset: safePluginImageUrl(it && it.icon_ref, options),
            assetKey: String((it && it.value) || ""),
          })).filter((it) => it.value || it.asset || it.assetKey);
          if (items.length) {
            groups.push({
              type: "icon_strip",
              layout: g.layout === "stack" ? "stack" : "row",
              label: String(g.title || ""),
              items,
            });
          }
        } else if (g.kind === "stats") {
          const entries = (Array.isArray(g.stats) ? g.stats : (Array.isArray(g.entries) ? g.entries : []))
            .filter((entry) => entry && typeof entry.label === "string" && typeof entry.value === "string")
            .map((entry) => ({ label: entry.label, value: entry.value }));
          if (entries.length) {
            groups.push({ type: "stats", items: entries });
          }
        } else if (g.kind === "key_values") {
          const entries = (Array.isArray(g.entries) ? g.entries : (Array.isArray(g.stats) ? g.stats : []))
            .filter((entry) => entry && typeof entry.label === "string" && typeof entry.value === "string")
            .map((entry) => ({ label: entry.label, value: entry.value }));
          if (entries.length) {
            groups.push({ type: "key_values", items: entries });
          }
        }
      }
      return groups;
    }

    const summary = clip.markers && typeof clip.markers === "object"
      ? clip.markers.player_summary
      : null;
    const metadataPanel = presentation && presentation.metadata_panel && typeof presentation.metadata_panel === "object"
      ? presentation.metadata_panel
      : null;
    const ddOptions = {
      ...(options && typeof options === "object" ? options : {}),
      data_dragon: (options && options.data_dragon) || (presentation && presentation.data_dragon) || undefined,
    };
    return adaptLegacyMetadataGroups(summary, metadataPanel, ddOptions);
  };

  const markerLabel = (kind, presentation) => {
    const configured = markerKindConfig(kind, presentation);
    return String(
      configured.label
        || String(kind || "Other").replace(/([a-z])([A-Z])/g, "$1 $2")
    );
  };

  const eventRailIcon = (kind, presentation) => {
    const icons = presentation
      && presentation.event_rail
      && presentation.event_rail.icons
      && typeof presentation.event_rail.icons === "object"
      ? presentation.event_rail.icons
      : null;
    const iconValue = ownObjectValue(icons, kind);
    const configured = typeof iconValue === "string" ? iconValue : "";
    if (configured.trim()) return configured.trim();
    const markerIcon = markerKindConfig(kind, presentation).icon;
    return typeof markerIcon === "string" ? markerIcon.trim() : "";
  };

  const safeMarkerImage = (value) => {
    const image = typeof value === "string" ? value.trim() : "";
    if (!image) return "";
    if (image.startsWith("assets/")) {
      return /^assets\/markers\/[a-z0-9][a-z0-9-]*\.png$/i.test(image)
        ? resolveImageRef(image, { sink: "mask", allowRemote: false, allowDataUrl: false })
        : "";
    }
    return resolveImageRef(image, { sink: "mask", allowRemote: false, allowLocalAsset: false });
  };

  const markerEventText = (marker, presentation) => {
    if (marker && marker.pluginMarker) {
      const base = (typeof marker.label === "string" && marker.label.trim())
        || markerLabel(marker.kind, presentation);
      const extraBadges = Array.isArray(marker.badges)
        ? marker.badges.filter((b) => typeof b === "string" && b.trim() && b.trim().toLowerCase() !== base.toLowerCase())
        : [];
      const badgeSuffix = extraBadges.length ? ` · ${extraBadges.join(" · ")}` : "";
      const actor = typeof marker.actor === "string" ? marker.actor.trim() : "";
      const target = typeof marker.victim === "string" ? marker.victim.trim() : "";
      const participant = actor && target
        ? ` · ${actor} → ${target}`
        : (actor ? ` · ${actor}` : (target ? ` · ${target}` : ""));
      return `${base}${badgeSuffix}${participant}`;
    }
    const label = markerLabel(marker && marker.kind, presentation);
    const actor = marker && marker.actor ? ` · ${marker.actor}` : "";
    return `${label}${actor}`;
  };

  const playerIdentityKey = (value) => {
    const trimmed = String(value || "").trim();
    const withoutTag = trimmed.split("#")[0].trim();
    return withoutTag.toLowerCase();
  };

  const playerInitials = (value) => {
    const letters = String(value || "").match(/[A-Za-z0-9]/g) || [];
    return (letters.slice(0, 2).join("").toUpperCase() || "?").slice(0, 2);
  };

  const eventRailDataDragonAliases = (presentation) => {
    const fields = presentation
      && presentation.metadata_panel
      && Array.isArray(presentation.metadata_panel.fields)
      ? presentation.metadata_panel.fields
      : [];
    const portrait = fields.find((field) =>
      field
        && field.asset_key_format === "data_dragon_champion"
        && field.asset_aliases
        && typeof field.asset_aliases === "object"
    );
    return portrait ? portrait.asset_aliases : {};
  };

  const participantForName = (summary, name) => {
    const key = playerIdentityKey(name);
    if (!key || !summary || !Array.isArray(summary.participants)) return null;
    return summary.participants.find((participant) =>
      playerIdentityKey(participant && participant.player_name) === key
        || playerIdentityKey(participant && participant.champion_name) === key
    ) || null;
  };

  const localPlayerKey = (summary) =>
    playerIdentityKey(summary && (summary.player_name || summary.champion_name));

  const localTeam = (summary) => String(summary && summary.team || "").trim();

  const participantSlot = (name, summary, presentation, options) => {
    const participant = participantForName(summary, name);
    if (!participant) return null;
    const displayName = String(name || participant.player_name || participant.champion_name || "").trim();
    const champion = String(participant.champion_name || "").trim();
    if (!displayName || !champion) return null;
    const aliases = eventRailDataDragonAliases(presentation);
    const assetKey = dataDragonChampionKey(champion, aliases);
    const asset = dataDragonAsset("champion", assetKey, options, /^[A-Za-z0-9]+$/);
    const slot = {
      name: displayName,
      champion,
      team: String(participant.team || "").trim(),
      assetKey,
    };
    if (asset) slot.asset = asset;
    slot.initials = playerInitials(displayName);
    slot.local = playerIdentityKey(displayName) === localPlayerKey(summary);
    return slot;
  };

  const eventRailActorIconSlot = (name, presentation, options = {}) => {
    const rawName = String(name || "").trim();
    const actorIcons = presentation
      && presentation.event_rail
      && Array.isArray(presentation.event_rail.actor_icons)
      ? presentation.event_rail.actor_icons
      : [];
    if (!rawName || !actorIcons.length) return null;
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    for (const config of actorIcons) {
      if (!config || typeof config !== "object") continue;
      const prefix = String(config.prefix || "").trim();
      const exact = String(config.match || "").trim();
      const matches = exact ? rawName === exact : prefix && rawName.startsWith(prefix);
      if (!matches) continue;
      const rawAsset = String(config.asset || "").trim();
      const asset = resolveImageRef(rawAsset, { sink: "img", proxyUrl });
      const displayName = String(config.name || rawName).trim();
      if (!asset || !displayName) return null;
      return {
        name: displayName,
        asset,
        initials: playerInitials(displayName),
        local: false,
      };
    }
    return null;
  };

  const markerRailConfig = (kind, presentation) => {
    const configured = markerKindConfig(kind, presentation).rail;
    return configured && typeof configured === "object" ? configured : {};
  };

  const eventAllegiance = (summary, actorSlot, railConfig = {}) => {
    const configured = String(railConfig.allegiance || "").trim();
    if (configured === "friendly" || configured === "enemy" || configured === "neutral") {
      return configured;
    }
    const actorTeam = actorSlot && actorSlot.team ? actorSlot.team : "";
    const ownTeam = localTeam(summary);
    if (!actorTeam || !ownTeam) return "neutral";
    return actorTeam === ownTeam ? "friendly" : "enemy";
  };

  const matchEventDefaults = () => ({
    enabled: true,
    user_kills: true,
    user_deaths: true,
    user_assists: true,
    team_kills: true,
    team_deaths: true,
    enemy_kills: true,
    enemy_deaths: true,
    objectives: true,
    turrets: true,
  });

  const timelineMarkerDefaults = () => ({
    enabled: true,
    user_kills: true,
    user_deaths: true,
    user_assists: true,
    objectives: true,
    turrets: true,
  });

  const normalizeBooleanGroup = (settings, defaults) => {
    const source = settings && typeof settings === "object" ? settings : {};
    const out = {};
    for (const [key, fallback] of Object.entries(defaults)) {
      out[key] = Object.prototype.hasOwnProperty.call(source, key)
        ? source[key] !== false
        : fallback;
    }
    return out;
  };

  const normalizeGameReviewSettings = (settings) => {
    const source = settings && typeof settings === "object" ? settings : {};
    return {
      enabled: Object.prototype.hasOwnProperty.call(source, "enabled")
        ? source.enabled !== false
        : true,
      match_events: normalizeBooleanGroup(source.match_events, matchEventDefaults()),
      timeline_markers: normalizeBooleanGroup(source.timeline_markers, timelineMarkerDefaults()),
    };
  };

  const markerRelation = (summary, name) => {
    const key = playerIdentityKey(name);
    if (!key || !summary) return "";
    if (key === localPlayerKey(summary)) return "user";
    const participant = participantForName(summary, name);
    if (!participant) return "";
    const participantTeam = String(participant.team || "").trim();
    const ownTeam = localTeam(summary);
    if (!participantTeam || !ownTeam) return "";
    return participantTeam === ownTeam ? "team" : "enemy";
  };

  const markerHasLocalAssist = (marker, summary) => {
    const localKey = localPlayerKey(summary);
    if (!localKey) return marker && marker.involves_local_player === true;
    return Array.isArray(marker && marker.assisters)
      && marker.assisters.some((name) => playerIdentityKey(name) === localKey);
  };

  // Filter semantics key on the marker's category (profile-declared, with the
  // built-in kind table as fallback), not on game-specific kind names. A game
  // profile opts a kind into a surface by giving it a filtered category
  // (kill/death/assist/objective/structure); annotation echoes like sprees and
  // info events stay off both surfaces.
  const isObjectiveMarker = (marker, presentation) =>
    Boolean(marker) && markerCategory(marker.kind, presentation) === "objective";

  const isStructureMarker = (marker, presentation) =>
    Boolean(marker) && markerCategory(marker.kind, presentation) === "structure";

  const isKillMarker = (marker, presentation) =>
    Boolean(marker) && markerCategory(marker.kind, presentation) === "kill";

  const isLocalKill = (marker, summary, presentation) =>
    isKillMarker(marker, presentation)
      && (markerRelation(summary, marker.actor) === "user"
        || (marker.involves_local_player === true && markerRelation(summary, marker.victim) !== "user"));

  const isLocalDeath = (marker, summary, presentation) =>
    Boolean(marker)
      && (markerCategory(marker.kind, presentation) === "death"
        || (isKillMarker(marker, presentation) && markerRelation(summary, marker.victim) === "user"))
      && (markerRelation(summary, marker.victim) === "user" || marker.involves_local_player === true);

  const isLocalAssist = (marker, summary, presentation) =>
    Boolean(marker) && markerCategory(marker.kind, presentation) === "assist"
      && (markerRelation(summary, marker.actor) === "user"
        || markerHasLocalAssist(marker, summary)
        || marker.involves_local_player === true);

  const matchEventEnabled = (marker, summary, settings, presentation) => {
    if (isLocalKill(marker, summary, presentation)) return settings.user_kills;
    if (isLocalDeath(marker, summary, presentation)) return settings.user_deaths;
    if (isLocalAssist(marker, summary, presentation)) return settings.user_assists;
    if (isKillMarker(marker, presentation)) {
      const actorRelation = markerRelation(summary, marker.actor);
      const victimRelation = markerRelation(summary, marker.victim);
      return (actorRelation === "team" && settings.team_kills)
        || (victimRelation === "team" && settings.team_deaths)
        || (actorRelation === "enemy" && settings.enemy_kills)
        || (victimRelation === "enemy" && settings.enemy_deaths);
    }
    if (isObjectiveMarker(marker, presentation)) return settings.objectives;
    // The saved settings key stays "turrets" (its League-era name) so existing
    // user settings keep working; it governs the whole structure category.
    if (isStructureMarker(marker, presentation)) return settings.turrets;
    return false;
  };

  const timelineMarkerEnabled = (marker, summary, settings, presentation) => {
    if (isLocalKill(marker, summary, presentation)) return settings.user_kills;
    if (isLocalDeath(marker, summary, presentation)) return settings.user_deaths;
    if (isLocalAssist(marker, summary, presentation)) return settings.user_assists;
    if (isObjectiveMarker(marker, presentation)) return settings.objectives;
    if (isStructureMarker(marker, presentation)) return settings.turrets;
    return false;
  };

  const reviewMatchEventMarkers = (markers, summary = null, settings = null, presentation = null) => {
    const normalized = normalizeGameReviewSettings(settings);
    if (!normalized.enabled || !normalized.match_events.enabled) return [];
    return (markers || []).filter((marker) =>
      matchEventEnabled(marker, summary, normalized.match_events, presentation)
    );
  };

  const reviewTimelineMarkers = (markers, summary = null, settings = null, presentation = null) => {
    const normalized = normalizeGameReviewSettings(settings);
    if (!normalized.enabled || !normalized.timeline_markers.enabled) return [];
    return (markers || []).filter((marker) =>
      timelineMarkerEnabled(marker, summary, normalized.timeline_markers, presentation)
    );
  };

  // Bookmarks are user-placed, so they deliberately skip the game-review
  // filters above: they must show on clips with no detected game and must not
  // disappear because someone turned a game's marker categories off. Shaping
  // them like markers lets the pins, marker count, prev/next
  // navigation and drag snapping treat them as one list.
  const isBookmarkMarker = (marker) =>
    Boolean(marker) && marker.kind === BOOKMARK_KIND;

  const bookmarkMarkers = (bookmarks) => {
    const seen = new Set();
    const out = [];
    for (const bookmark of Array.isArray(bookmarks) ? bookmarks : []) {
      // Only a real number is a time: Number(null) and Number("") are 0, which
      // would plant a phantom bookmark at the very start of the clip.
      const t_s = markerTimeS(bookmark);
      if (!Number.isFinite(t_s) || t_s < 0 || seen.has(t_s)) continue;
      seen.add(t_s);
      out.push({ t_s, kind: BOOKMARK_KIND });
    }
    return out.sort((a, b) => a.t_s - b.t_s);
  };

  const withBookmarks = (markers, bookmarks) =>
    [...(markers || []), ...bookmarkMarkers(bookmarks)].sort((a, b) => a.t_s - b.t_s);

  const gameEventRailItem = (marker, summary = null, presentation = null, options = {}) => {
    const kind = marker && marker.kind ? marker.kind : "Other";
    const category = markerCategoryFor(marker, presentation);
    const label = (marker && marker.pluginMarker && typeof marker.label === "string" && marker.label.trim())
      || markerLabel(kind, presentation);
    const railConfig = markerRailConfig(kind, presentation);
    const allegiance = marker && marker.pluginMarker && typeof marker.allegiance === "string"
      ? marker.allegiance
      : eventAllegiance(summary, null, railConfig);
    const item = {
      layout: "text",
      kind,
      category,
      allegiance,
      label,
      text: markerEventText(marker, presentation),
    };
    const proxyUrl = options && typeof options.proxyUrl === "function" ? options.proxyUrl : undefined;
    const rawIcon = eventRailIcon(kind, presentation);
    const icon = rawIcon ? resolveImageRef(rawIcon, { sink: "img", proxyUrl }) : "";
    if (icon) item.icon = icon;

    if (marker && marker.pluginMarker) {
      const pluginIcon = safePluginImageUrl(
        ownObjectValue(options.pluginKinds, kind)?.icon_ref, { sink: "img", proxyUrl },
      );
      if (marker.imageKey || marker.targetImageKey || pluginIcon) {
        const images = options.pluginImages;
        const imageForKey = (key) => key && images && Object.prototype.hasOwnProperty.call(images, key)
          ? safePluginImageUrl(images[key], { sink: "img", proxyUrl })
          : "";
        const actorImage = imageForKey(marker.imageKey);
        const targetImage = imageForKey(marker.targetImageKey);
        const slot = (name, asset) => asset
          ? { name, asset, initials: playerInitials(name) }
          : eventRailActorIconSlot(name, presentation, options);
        item.icon = (!marker.actor && actorImage) || pluginIcon || item.icon;
        item.actor = slot(marker.actor, marker.actor ? actorImage : "");
        item.victim = slot(marker.victim, targetImage);
        item.layout = item.actor && item.victim ? "duel" : "actor_event";
        return item;
      }
    }

    const railLayout = String(railConfig.layout || "").trim();
    if (railLayout === "duel") {
      const actor = participantSlot(marker && marker.actor, summary, presentation, options);
      const victim = participantSlot(marker && marker.victim, summary, presentation, options);
      if (actor && victim) {
        item.layout = "duel";
        item.allegiance = eventAllegiance(summary, actor, railConfig);
        item.actor = actor;
        item.victim = victim;
      }
    } else if (railLayout === "actor_event" && item.icon) {
      const actor = participantSlot(marker && marker.actor, summary, presentation, options)
        || eventRailActorIconSlot(marker && marker.actor, presentation, options);
      item.layout = "actor_event";
      if (actor) {
        item.allegiance = eventAllegiance(summary, actor, railConfig);
        item.actor = actor;
      }
    }

    return item;
  };

  const resolveReviewRail = (clip, options = {}) => {
    const opts = options && typeof options === "object" ? options : {};
    const group = opts.activeGroup && typeof opts.activeGroup === "object" ? opts.activeGroup : null;
    if (group && Array.isArray(group.members)) {
      const count = group.members.length;
      return {
        mode: "group",
        collapsible: true,
        toggleSubject: "group clips",
        title: String(group.name || ""),
        summary: `${count} clip${count === 1 ? "" : "s"} · drag to reorder`,
        items: group.members.map((member, index) => ({
          index,
          clip: member,
          path: member && member.path ? member.path : "",
        })),
      };
    }

    if (!clip || opts.reviewEnabled === false) {
      return { mode: "none", collapsible: false, toggleSubject: "match events", title: "", summary: "", items: [] };
    }

    const presentation = opts.presentation && typeof opts.presentation === "object" ? opts.presentation : null;
    const reviewSettings = normalizeGameReviewSettings(opts.reviewSettings);
    if (!reviewSettings.enabled) {
      return { mode: "none", collapsible: false, toggleSubject: "match events", title: "", summary: "", items: [] };
    }

    const rawDuration = Number(opts.duration);
    const duration = Number.isFinite(rawDuration) && rawDuration > 0
      ? rawDuration
      : (Number.isFinite(clip.duration_s)
        ? clip.duration_s
        : (clip.markers && Number.isFinite(clip.markers.duration_s) ? clip.markers.duration_s : 0));

    const ddOptions = {
      ...opts,
      data_dragon: opts.data_dragon || (presentation && presentation.data_dragon) || undefined,
      pluginImages: clip.plugin_data_v1?.images,
      pluginKinds: clip.plugin_data_v1?.kinds,
    };

    // 1. Events mode (native match events or plugin_data v1 markers).
    const manifestEventRail = presentation && presentation.event_rail && typeof presentation.event_rail === "object"
      ? presentation.event_rail
      : null;
    const hasPluginMarkers = Boolean(
      clip.plugin_data_v1
      && Array.isArray(clip.plugin_data_v1.markers)
      && clip.plugin_data_v1.markers.length
    );
    const eventRailEnabled = manifestEventRail
      ? Boolean(manifestEventRail.enabled)
      : hasPluginMarkers;

    let markers = Array.isArray(opts.markers) ? opts.markers : null;
    if (!markers) {
      if (clip.plugin_data_v1 || clip.plugin_summary) {
        markers = hasPluginMarkers ? pluginReviewMarkers(clip.plugin_data_v1, opts) : [];
      } else {
        markers = reviewMatchEventMarkers(
          clip.markers && Array.isArray(clip.markers.markers) ? clip.markers.markers : [],
          clip.markers ? clip.markers.player_summary : null,
          reviewSettings,
          presentation,
        );
      }
    }

    if (eventRailEnabled && markers.length) {
      const playerSummary = clip.markers ? clip.markers.player_summary : null;
      const title = (manifestEventRail && typeof manifestEventRail.title === "string" && manifestEventRail.title.trim())
        || (clip.plugin_data_v1 ? "Match events" : (clip.game && clip.game.name ? `${clip.game.name} events` : "Events"));
      return {
        mode: "events",
        collapsible: true,
        toggleSubject: "match events",
        title,
        summary: markerSummary(markers),
        items: markers.map((marker, index) => ({
          index,
          t_s: Number(marker && marker.t_s) || 0,
          marker,
          view: gameEventRailItem(marker, playerSummary, presentation, ddOptions),
        })),
      };
    }

    // 2. Intervals mode (native plays such as osu!, or plugin_data v1 intervals).
    const manifestPlayRail = presentation && presentation.play_rail && typeof presentation.play_rail === "object"
      ? presentation.play_rail
      : null;
    const plays = Array.isArray(opts.plays)
      ? opts.plays
      : (clip.markers && Array.isArray(clip.markers.plays) ? clip.markers.plays : []);

    if (manifestPlayRail && manifestPlayRail.enabled && plays.length) {
      const blocks = playBlocks(plays, duration);
      return {
        mode: "intervals",
        collapsible: false,
        toggleSubject: "match events",
        title: (typeof manifestPlayRail.title === "string" && manifestPlayRail.title.trim()) || "Set plays",
        summary: playSummary(plays),
        items: blocks.map((play, index) => {
          const view = playRailItem(play.play, opts);
          const exportRange = playExportRange(play.play);
          return {
            index,
            start: play.start,
            end: play.end,
            hasEnd: play.hasEnd,
            title: view.artistTitle || view.title,
            fullTitle: view.title,
            difficulty: view.difficulty || "",
            mods: view.mods || "",
            starRating: view.starRating || "",
            coverUrl: view.coverUrl || "",
            fallbackThumb: "osu!",
            meta: view.meta || view.time,
            time: view.time,
            tooltip: [view.title, view.meta, view.time].filter(Boolean).join("\n"),
            exportRange: exportRange ? { start: play.start, end: play.end } : null,
            stats: [],
            url: "",
          };
        }),
      };
    }

    const pluginIntervals = pluginReviewIntervals(clip.plugin_data_v1, duration, opts);
    const pluginIntervalsAllowed = manifestPlayRail ? manifestPlayRail.enabled !== false : true;
    if (pluginIntervalsAllowed && pluginIntervals.length) {
      const title = (manifestPlayRail && typeof manifestPlayRail.title === "string" && manifestPlayRail.title.trim())
        || "Intervals";
      return {
        mode: "intervals",
        collapsible: false,
        toggleSubject: "match events",
        title,
        summary: `${pluginIntervals.length} ${pluginIntervals.length === 1 ? "interval" : "intervals"}`,
        items: pluginIntervals.map((iv, index) => {
          const timeLabel = iv.hasEnd
            ? `${fmtTenths(iv.start)}-${fmtTenths(iv.end)}`
            : fmtTenths(iv.start);
          const statsText = Array.isArray(iv.stats) && iv.stats.length
            ? iv.stats.map((s) => `${s.label}: ${s.value}`).join(" · ")
            : "";
          const metaParts = [iv.details, statsText].filter(Boolean);
          const meta = metaParts.join(" · ") || timeLabel;
          return {
            index,
            start: iv.start,
            end: iv.end,
            hasEnd: iv.hasEnd,
            title: iv.title,
            fullTitle: iv.title,
            difficulty: "",
            mods: "",
            starRating: "",
            coverUrl: iv.imageUrl || "",
            fallbackThumb: "◆",
            meta,
            time: timeLabel,
            tooltip: [iv.title, metaParts.join(" · "), timeLabel].filter(Boolean).join("\n"),
            exportRange: playExportRange(iv),
            stats: iv.stats || [],
            url: safeExternalHttpsUrl(iv.url),
          };
        }),
      };
    }

    return { mode: "none", collapsible: false, toggleSubject: "match events", title: "", summary: "", items: [] };
  };

  const RULER_STEPS_S = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];

  // Labeled marks at "nice" intervals across an arbitrary window. Picks the step
  // from the visible span (not the clip length) so a zoomed-in ruler stays
  // readable, and emits only the marks that fall inside the window.
  const rulerMarksRange = (viewStart, viewSpan, maxMarks) => {
    if (!Number.isFinite(viewSpan) || viewSpan <= 0) return [];
    const step =
      RULER_STEPS_S.find((s) => viewSpan / s <= maxMarks - 1) ??
      RULER_STEPS_S[RULER_STEPS_S.length - 1];
    const viewEnd = viewStart + viewSpan;
    const first = Math.ceil(viewStart / step - 1e-9) * step;
    const marks = [];
    for (let t = first; t <= viewEnd + 1e-6; t += step) {
      marks.push({ t, label: fmtDur(t) });
    }
    return marks;
  };

  // Whole-clip ruler (window starting at 0) — the zoomed-out default.
  const rulerMarks = (duration, maxMarks) => {
    if (!Number.isFinite(duration) || duration <= 0) return [];
    return rulerMarksRange(0, duration, maxMarks);
  };

  // Bucket clips by session folder; legacy root clips fall under "Earlier".
  // Groups and the clips inside them sort newest-first.
  const sessionGroups = (clips) => {
    const order = [];
    const byLabel = Object.create(null);
    for (const c of clips) {
      const label = c.session ? c.session : "Earlier";
      if (!byLabel[label]) {
        byLabel[label] = [];
        order.push(label);
      }
      byLabel[label].push(c);
    }
    const groups = order.map((label) => ({
      label,
      clips: byLabel[label].slice().sort((a, b) => b.modified_unix - a.modified_unix),
    }));
    groups.sort((a, b) => b.clips[0].modified_unix - a.clips[0].modified_unix);
    return groups;
  };

  const formatClipTitle = PresentationCore.formatClipTitle;

  // Prefer the backend's stable clip kind. Older clips can still be classified
  // from their on-disk names.
  const clipKind = (clip) => {
    const explicit = clip && typeof clip === "object" ? String(clip.kind || "").trim() : "";
    if (explicit === "replay" || explicit === "session" || explicit === "trim" || explicit === "compilation") return explicit;
    const n = typeof clip === "string" ? clip : String(clip && clip.name || "");
    if (/_trim_/.test(n)) return "trim";
    if (/^session_/.test(n)) return "session";
    return "replay";
  };

  // Space and Enter activate whatever has focus (button, link, menu item, select,
  // text field); the global playback shortcuts must not swallow them. Seek and
  // letter keys are unaffected so they keep working after clicking a control.
  const FOCUS_ACTIVATION_TAGS = new Set(["BUTTON", "A", "SUMMARY", "INPUT", "SELECT", "TEXTAREA", "OPTION"]);
  const FOCUS_ACTIVATION_ROLES = new Set([
    "button", "link", "menuitem", "menuitemcheckbox", "menuitemradio", "tab", "checkbox", "radio", "switch", "option",
  ]);
  const keyDefersToFocusedControl = (code, target) => {
    if (code !== "Space" && code !== "Enter") return false;
    if (!target) return false;
    if (target.isContentEditable) return true;
    if (FOCUS_ACTIVATION_TAGS.has(String(target.tagName || "").toUpperCase())) return true;
    const role = typeof target.getAttribute === "function" ? target.getAttribute("role") : target.role;
    return FOCUS_ACTIVATION_ROLES.has(String(role || "").toLowerCase());
  };

  const keyIntent = (code, shiftKey) => {
    switch (code) {
      case "Space":
      case "KeyK":
        return { kind: "toggle-play" };
      // Arrows are the coarse seek keys (Shift for a shorter nudge); J/L are
      // the frame-aligned step keys.
      case "ArrowLeft":
        return { kind: "seek-by", seconds: shiftKey ? -1 : -5 };
      case "ArrowRight":
        return { kind: "seek-by", seconds: shiftKey ? 1 : 5 };
      case "KeyJ":
        return { kind: "step-frame", dir: -1 };
      case "KeyL":
        return { kind: "step-frame", dir: 1 };
      case "Comma":
        return { kind: "seek-by", seconds: -0.1 };
      case "Period":
        return { kind: "seek-by", seconds: 0.1 };
      case "KeyI":
        return { kind: "set-in" };
      case "KeyO":
        return { kind: "set-out" };
      case "KeyM":
        return { kind: shiftKey ? "prev-marker" : "next-marker" };
      // Zoom: +/- step at the playhead, \ fits the clip, Shift+\ fits the trim.
      case "Equal":
      case "NumpadAdd":
        return { kind: "zoom", factor: 0.5 };
      case "Minus":
      case "NumpadSubtract":
        return { kind: "zoom", factor: 2 };
      case "Backslash":
        return shiftKey ? { kind: "zoom-fit" } : { kind: "zoom-selection" };
      case "KeyZ":
        return shiftKey ? { kind: "zoom-fit" } : null;
      case "Home":
        return { kind: "seek-to", seconds: 0 };
      case "End":
        return { kind: "seek-to-end" };
      case "ArrowUp":
        return { kind: "prev-edit" };
      case "ArrowDown":
        return { kind: "next-edit" };
      case "KeyF":
        return { kind: "toggle-fullscreen" };
      case "Escape":
        return { kind: "close" };
      default:
        return null;
    }
  };

  const functionKeyNumber = (ev) => {
    const raw = String(ev.code || ev.key || "").toUpperCase();
    const match = raw.match(/^F([1-9]|1[0-9]|2[0-4])$/);
    return match ? Number(match[1]) : null;
  };

  const keyboardHotkeyName = (ev) => {
    const code = String(ev.code || "");
    const keyMatch = code.match(/^Key([A-Z])$/);
    if (keyMatch) return keyMatch[1];
    const digitMatch = code.match(/^Digit([0-9])$/);
    if (digitMatch) return digitMatch[1];
    switch (code) {
      case "ArrowUp":
      case "ArrowDown":
      case "ArrowLeft":
      case "ArrowRight":
      case "Space":
      case "Enter":
      case "Tab":
      case "Backspace":
      case "Delete":
      case "Insert":
      case "Home":
      case "End":
      case "PageUp":
      case "PageDown":
      case "Minus":
      case "Equal":
      case "BracketLeft":
      case "BracketRight":
      case "Backslash":
      case "Semicolon":
      case "Quote":
      case "Comma":
      case "Period":
      case "Slash":
      case "Backquote":
        return code;
      default:
        return null;
    }
  };

  const isReservedHotkey = (key, ctrl, alt, shift) => {
    if (key === "Tab" && alt) return true;
    if (key === "F4" && alt) return true;
    if (key === "Delete" && ctrl && alt) return true;
    return false;
  };

  const hotkeyFromKeyEvent = (ev) => {
    if (ev.code === "Escape" || ev.key === "Escape") return { kind: "cancel" };
    if (
      ev.code === "ControlLeft" ||
      ev.code === "ControlRight" ||
      ev.code === "AltLeft" ||
      ev.code === "AltRight" ||
      ev.code === "ShiftLeft" ||
      ev.code === "ShiftRight"
    ) {
      return { kind: "pending", message: "Now press an F-key, mouse button, or keyboard key." };
    }

    const key = functionKeyNumber(ev);
    let hotkeyKey = null;
    let needsModifier = false;
    if (key) {
      if (key === 12) {
        return { kind: "invalid", message: "F12 is reserved by Windows for debuggers." };
      }
      hotkeyKey = `F${key}`;
    } else {
      hotkeyKey = keyboardHotkeyName(ev);
      needsModifier = true;
    }
    if (!hotkeyKey) {
      return { kind: "invalid", message: "Use an F-key, mouse button, or Ctrl/Alt/Shift plus a keyboard key." };
    }
    if (needsModifier && !ev.ctrlKey && !ev.altKey && !ev.shiftKey) {
      return { kind: "invalid", message: "Use Ctrl, Alt, or Shift with this key." };
    }
    if (isReservedHotkey(hotkeyKey, ev.ctrlKey, ev.altKey, ev.shiftKey)) {
      return { kind: "invalid", message: "That shortcut is reserved by Windows." };
    }

    const parts = [];
    if (ev.ctrlKey) parts.push("Ctrl");
    if (ev.altKey) parts.push("Alt");
    if (ev.shiftKey) parts.push("Shift");
    parts.push(hotkeyKey);
    return { kind: "captured", value: parts.join("+") };
  };

  const mouseButtonHotkeyName = (button) => {
    switch (Number(button)) {
      case 1:
        return "Middle";
      case 3:
        return "Mouse4";
      case 4:
        return "Mouse5";
      default:
        return null;
    }
  };

  const hotkeyFromMouseEvent = (ev) => {
    const key = mouseButtonHotkeyName(ev.button);
    if (!key) {
      return { kind: "invalid", message: "Use middle, Mouse4, or Mouse5 as a mouse shortcut." };
    }

    const parts = [];
    if (ev.ctrlKey) parts.push("Ctrl");
    if (ev.altKey) parts.push("Alt");
    if (ev.shiftKey) parts.push("Shift");
    parts.push(key);
    return { kind: "captured", value: parts.join("+") };
  };

  const displayBounds = (displays) => {
    if (!displays.length) return { x: 0, y: 0, width: 0, height: 0 };
    const left = Math.min(...displays.map((d) => d.x));
    const top = Math.min(...displays.map((d) => d.y));
    const right = Math.max(...displays.map((d) => d.x + d.width));
    const bottom = Math.max(...displays.map((d) => d.y + d.height));
    return { x: left, y: top, width: right - left, height: bottom - top };
  };

  const displayMapLayout = (displays, viewportW, viewportH, padding = 10) => {
    const bounds = displayBounds(displays);
    const innerW = Math.max(1, viewportW - padding * 2);
    const innerH = Math.max(1, viewportH - padding * 2);
    const scale = bounds.width && bounds.height
      ? Math.min(innerW / bounds.width, innerH / bounds.height)
      : 1;
    return {
      bounds,
      scale,
      width: bounds.width * scale + padding * 2,
      height: bounds.height * scale + padding * 2,
      displays: displays.map((d) => ({
        id: d.id,
        left: padding + (d.x - bounds.x) * scale,
        top: padding + (d.y - bounds.y) * scale,
        width: d.width * scale,
        height: d.height * scale,
      })),
    };
  };

  const displayMapHeight = (displays, viewportW, padding = 10, minH = 180, maxH = 420) => {
    const bounds = displayBounds(displays);
    if (!bounds.width || !bounds.height) return minH;
    const innerW = Math.max(1, viewportW - padding * 2);
    const height = bounds.height * (innerW / bounds.width) + padding * 2;
    return Math.max(minH, Math.min(maxH, height));
  };

  const regionForDisplay = (display) => ({
    display_id: display.id,
    x: display.x,
    y: display.y,
    width: display.width,
    height: display.height,
  });

  const evenSize = (value, max) => {
    const clamped = Math.max(2, Math.min(Math.round(value || 2), max));
    return clamped % 2 === 0 ? clamped : Math.max(2, clamped - 1);
  };

  const clampRegionToDisplay = (region, display) => {
    const width = evenSize(region.width, display.width);
    const height = evenSize(region.height, display.height);
    const minX = display.x;
    const minY = display.y;
    const maxX = display.x + display.width - width;
    const maxY = display.y + display.height - height;
    const x = Math.max(minX, Math.min(maxX, Math.round(region.x || 0)));
    const y = Math.max(minY, Math.min(maxY, Math.round(region.y || 0)));
    return { display_id: display.id, x, y, width, height };
  };

  const alignRegion = (region, display, align) => {
    const next = clampRegionToDisplay(region, display);
    switch (align) {
      case "left":
        next.x = display.x;
        break;
      case "right":
        next.x = display.x + display.width - next.width;
        break;
      case "top":
        next.y = display.y;
        break;
      case "bottom":
        next.y = display.y + display.height - next.height;
        break;
      case "center":
        next.x = Math.round(display.x + (display.width - next.width) / 2);
        next.y = Math.round(display.y + (display.height - next.height) / 2);
        break;
    }
    return next;
  };

  const reviewAudioOutputDecision = (mode, muted, volume) => {
    const value = Number(volume);
    const normalizedVolume = Number.isFinite(value) ? Math.max(0, Math.min(1, value)) : 1;
    const silenceAll = Boolean(muted) || normalizedVolume === 0;
    return {
      videoMuted: silenceAll || mode !== "direct",
      sidecarMuted: silenceAll || mode !== "sidecars",
      volume: normalizedVolume,
    };
  };

  // --- Review audio output reducer (plan 2026-11-29-review-audio-alignment) ---
  // The single source of truth for what the video and every review audio sidecar
  // should output. `review-audio-output.js` applies each transition in phases (mute,
  // commands, unmute) and is the only code that writes `muted`. Keys are opaque,
  // executor-issued and unique for the page lifetime; roles are `pending` (prepared,
  // never audible) and `active` (the promoted set).
  //
  // Alignment (Slice 1, the seek gate): an active sidecar is audible only when the
  // video is not seeking and the sidecar has no outstanding claim. A claim is issued
  // when the video starts seeking, on drift, or on a transport change, and is cleared
  // only by evidence: a live sample (attached by the executor to every event at apply
  // time) taken after the claim's own transition, with neither element seeking and
  // the sidecar on the playhead. Nothing else, no timer and no retry limit, clears it.
  const AUDIO_OUTPUT_MODES = ["direct", "muted", "sidecars"];
  const AUDIO_ALIGN_PAUSED_DEADBAND_S = AUDIO_SIDECAR_DRIFT_DEADBAND_S;
  // Playing claims (plan revision 5, from WebView2 measurements: seeks 1-40 ms,
  // play() to a moving clock 2-3 ms, no steady-state drift). A playing claim seeks
  // ahead of the playhead by the instance's own adaptive lead and clears within
  // 0.04 s; an aligned sidecar is re-claimed only past 0.10 s, so a borderline one
  // cannot flap between muted and audible.
  const AUDIO_ALIGN_PLAYING_TOLERANCE_S = 0.04;
  const AUDIO_ALIGN_DRIFT_TRIGGER_S = 0.1;
  const AUDIO_ALIGN_SEEK_LEAD_SEED_S = 0.015;
  const AUDIO_ALIGN_LEAD_ALPHA = 0.35;
  const AUDIO_ALIGN_LEAD_STEP_MAX_S = 0.08;
  const AUDIO_ALIGN_LEAD_MAX_S = 0.25;
  const AUDIO_ALIGN_END_MARGIN_S = 0.05;
  const AUDIO_ALIGN_SEEK_STALL_MS = 1000;
  const AUDIO_ALIGN_END_EPS_S = 0.001;
  const AUDIO_ALIGN_MAX_RETRIES = 5;
  const MEDIA_HAVE_METADATA = 1;
  const MEDIA_HAVE_CURRENT_DATA = 2;

  const createAudioOutputState = () => ({
    mode: "direct",
    userMuted: false,
    volume: 1,
    transport: { playing: false, rate: 1, videoSeeking: false, seekTarget: null },
    nextClaimId: 1,
    instances: {},
    // Slice 3: the current source, the one current track-selection request, the
    // single-flight preparation and the selection the active set plays.
    source: { clipPath: null, generation: null },
    request: null,
    prep: { inFlight: null },
    activeSelection: null,
    nextRequestId: 1,
    nextKey: 1,
  });

  const copyAudioOutputState = (state) => {
    const instances = {};
    for (const [key, instance] of Object.entries(state.instances)) {
      instances[key] = {
        ...instance,
        alignment: instance.alignment ? { ...instance.alignment } : null,
      };
    }
    const fresh = createAudioOutputState();
    const transport = { ...fresh.transport, ...(state.transport || {}) };
    return {
      ...fresh,
      ...state,
      transport,
      nextClaimId: state.nextClaimId || 1,
      instances,
      source: { ...fresh.source, ...(state.source || {}) },
      request: state.request ? { ...state.request, trackIds: [...state.request.trackIds], keys: [...state.request.keys] } : null,
      prep: { ...fresh.prep, ...(state.prep || {}) },
      activeSelection: state.activeSelection ? { ...state.activeSelection } : null,
    };
  };

  const sampledPlayhead = (event, state) => {
    const time = Number(event && event.video && event.video.playheadTime);
    if (Number.isFinite(time)) return time;
    const target = Number(state.transport.seekTarget);
    return Number.isFinite(target) ? target : 0;
  };

  const sampledNow = (event) => {
    const now = Number(event && event.video && event.video.now);
    return Number.isFinite(now) ? now : null;
  };

  const sidecarSample = (event, key) => (event && event.sidecars && event.sidecars[key]) || null;

  const finitePositive = (value) => {
    const number = Number(value);
    return value !== null && value !== undefined && Number.isFinite(number) && number > 0 ? number : null;
  };

  const sidecarDuration = (instance, sample) => {
    const live = Number(sample && sample.duration);
    const duration = Number.isFinite(live) ? live : Number(instance.duration);
    return Number.isFinite(duration) && duration >= 0 ? duration : null;
  };

  // A track shorter than the video is exhausted once the playhead reaches its end:
  // it is aligned there (paused) and must never be played, which would restart it.
  const sidecarExhausted = (instance, sample, playhead) => {
    const duration = sidecarDuration(instance, sample);
    return duration !== null && playhead >= duration - AUDIO_ALIGN_END_EPS_S;
  };

  // Where a playing seek may land: the video's end, the track's end, or the end of
  // the simple trim, whichever comes first (live values from the event's sample).
  const alignmentEndLimit = (instance, sample, event) => {
    const video = (event && event.video) || {};
    const limits = [sidecarDuration(instance, sample), finitePositive(video.duration), finitePositive(video.trimEnd)]
      .filter((limit) => limit !== null);
    return limits.length ? Math.min(...limits) : Infinity;
  };

  const seekLeadOf = (instance) => (
    Number.isFinite(instance.seekLead) ? instance.seekLead : AUDIO_ALIGN_SEEK_LEAD_SEED_S
  );

  // Active instances and the current request's prepared (pending) instances follow
  // the transport alike, so a prepared set is aligned before it is promoted.
  const requestOwns = (state, key) => Boolean(state.request && state.request.keys.includes(key));

  const alignableKeys = (state) => Object.entries(state.instances)
    .filter(([key, instance]) => instance.ready
      && (instance.role === "active" || (instance.role === "pending" && requestOwns(state, key))))
    .map(([key]) => key);

  const disposeActiveSet = (next, commands) => {
    for (const [key, instance] of Object.entries(next.instances)) {
      if (instance.role === "active") {
        delete next.instances[key];
        commands.push({ type: "dispose", key });
      }
    }
    next.activeSelection = null;
  };

  // Cancels the current request and disposes its prepared elements.
  const discardRequest = (next, commands) => {
    if (!next.request) return;
    for (const key of next.request.keys) {
      if (next.instances[key] && next.instances[key].role === "pending") {
        delete next.instances[key];
        commands.push({ type: "dispose", key });
      }
    }
    next.request = null;
  };

  const audioFailureReport = (state, kind, data) => ({
    type: "report",
    kind,
    clipPath: state.source.clipPath,
    sourceGeneration: state.source.generation,
    ...data,
  });

  const failRequest = (next, commands, detail) => {
    discardRequest(next, commands);
    commands.push(audioFailureReport(next, "requestFailed", { detail }));
  };

  const requestIsCurrent = (next, request) => Boolean(request)
    && request.clipPath === next.source.clipPath
    && request.sourceGeneration === next.source.generation;

  // Preparation is single-flight (the Rust side reuses deterministic temp paths and
  // prunes its cache by the protected paths): the current request starts only when
  // nothing is in flight, protecting every live element's file at that moment.
  const startPrepareIfIdle = (next, commands) => {
    const request = next.request;
    if (!request || request.phase !== "preparing" || request.started || next.prep.inFlight !== null) return;
    request.started = true;
    next.prep.inFlight = request.id;
    commands.push({
      type: "startPrepare",
      requestId: request.id,
      clipPath: request.clipPath,
      trackIds: [...request.trackIds],
      protectedPaths: Object.values(next.instances).map((instance) => instance.path).filter(Boolean),
    });
  };

  // Issues a fresh claim. `phase` is "held" while the video seeks (no sidecar seek
  // yet), "seeking" once a sidecar seek has been commanded, and "endzone" when a
  // playing claim has no room to seek before the end.
  const claimAlignment = (next, key, phase, target, event, retries = 0) => {
    next.instances[key].alignment = {
      claimId: next.nextClaimId,
      kind: next.transport.playing ? "playing" : "paused",
      phase,
      target,
      issuedAt: sampledNow(event),
      measured: false,
      retries,
    };
    next.nextClaimId += 1;
  };

  // Every play carries a playId, so a rejection of an earlier play is recognized as stale.
  const issuePlay = (next, key, commands) => {
    const instance = next.instances[key];
    instance.lastPlayId = (instance.lastPlayId || 0) + 1;
    commands.push({ type: "play", key, playId: instance.lastPlayId });
  };

  // Plans a claim for the current transport and commands it. Paused (or with
  // nothing left to play): seek straight to the playhead and stay paused. Playing:
  // seek ahead by the instance's lead and run, or wait in the end zone when there
  // is no room; the target is never clamped, so the lead never learns from a clamp.
  const planAlignment = (next, key, event, commands, retries = 0) => {
    const instance = next.instances[key];
    const sample = sidecarSample(event, key);
    const playhead = sampledPlayhead(event, next);
    const { playing, rate } = next.transport;
    if (!playing || sidecarExhausted(instance, sample, playhead)) {
      claimAlignment(next, key, "seeking", playhead, event, retries);
      commands.push({ type: "pause", key });
      commands.push({ type: "seek", key, time: playhead });
      commands.push({ type: "setRate", key, rate });
      return;
    }
    const target = playhead + seekLeadOf(instance) * rate;
    if (target >= alignmentEndLimit(instance, sample, event) - AUDIO_ALIGN_END_MARGIN_S) {
      claimAlignment(next, key, "endzone", playhead, event, retries);
      commands.push({ type: "pause", key });
      return;
    }
    claimAlignment(next, key, "seeking", target, event, retries);
    commands.push({ type: "seek", key, time: target });
    commands.push({ type: "setRate", key, rate });
    if (!sample || sample.paused) issuePlay(next, key, commands);
  };

  // An active set that cannot align or play falls back to direct playback; the
  // review player reverts its bookkeeping and the checkboxes on the report.
  // The rollback also cancels the current request: the review player reverts the
  // checkboxes to direct playback, so a replacement must not promote behind it.
  const rollbackActiveSet = (next, commands, detail) => {
    discardRequest(next, commands);
    disposeActiveSet(next, commands);
    next.mode = "direct";
    commands.push(audioFailureReport(next, "rollback", { detail }));
  };

  // A failing prepared instance fails only its request (the active set plays on);
  // a failing active instance rolls the active set back to direct.
  const failInstance = (next, key, commands, detail) => {
    if (next.instances[key] && next.instances[key].role === "pending") failRequest(next, commands, detail);
    else rollbackActiveSet(next, commands, detail);
  };

  // Re-plans a claim as an internal retry, or rolls the active set back past the
  // limit. Returns false after a rollback.
  const retryAlignment = (next, key, event, commands, reason) => {
    const retries = next.instances[key].alignment.retries + 1;
    if (retries > AUDIO_ALIGN_MAX_RETRIES) {
      failInstance(next, key, commands, `audio sidecar ${key} ${reason} after ${AUDIO_ALIGN_MAX_RETRIES} retries`);
      return false;
    }
    planAlignment(next, key, event, commands, retries);
    return true;
  };

  // The video finished seeking: every active ready sidecar gets a fresh claim for
  // the current transport, including any promoted while the video was seeking.
  const startAlignmentClaims = (next, event, commands) => {
    next.transport.videoSeeking = false;
    next.transport.seekTarget = null;
    for (const key of alignableKeys(next)) planAlignment(next, key, event, commands);
  };

  // Clears, retries or rolls back every claim issued before this transition, from
  // the event's live samples. A claim issued in this transition is never evaluated:
  // its samples predate its own seek. A miss counts only on the sidecar's own
  // observation (its `seeked`, `playing`, `timeupdate`) or a drift tick, never on
  // unrelated events such as a volume drag or another sidecar's snapshot.
  const evaluateAlignment = (next, event, firstNewClaimId, commands) => {
    const video = event && event.video;
    const type = event && event.type;
    if (!video || next.transport.videoSeeking || video.seeking) return;
    if (!(Number(video.readyState) >= MEDIA_HAVE_METADATA)) return;
    const playhead = sampledPlayhead(event, next);
    const now = sampledNow(event);
    for (const key of Object.keys(next.instances)) {
      const instance = next.instances[key];
      const alignment = instance && instance.alignment;
      if (!alignment || alignment.phase === "held" || alignment.claimId >= firstNewClaimId) continue;
      const sample = sidecarSample(event, key);
      if (alignment.phase === "endzone") {
        // Waits muted, without a timeout, until the (paused) track is exhausted; a
        // pause or a seek re-plans it, and so does room opening up again (the trim
        // end moved or simple trim turned off while playing).
        if (sample && sample.paused && sidecarExhausted(instance, sample, playhead)) {
          // Deliberately not `settled`: a pending short track is then planned once
          // more, which seeks it to its end, and it settles there with evidence.
          instance.alignment = null;
        } else if (next.transport.playing && !sidecarExhausted(instance, sample, playhead)
          && playhead + seekLeadOf(instance) * next.transport.rate
            < alignmentEndLimit(instance, sample, event) - AUDIO_ALIGN_END_MARGIN_S) {
          planAlignment(next, key, event, commands, alignment.retries);
        }
        continue;
      }
      if (!sample) continue;
      const own = type === "driftTick" || (type === "snapshot" && event.key === key);
      const stalled = type === "driftTick" && alignment.kind === "playing"
        && now !== null && alignment.issuedAt !== null
        && now - alignment.issuedAt > AUDIO_ALIGN_SEEK_STALL_MS;
      if (sample.seeking || !(Number(sample.readyState) >= MEDIA_HAVE_CURRENT_DATA)) {
        // A seek without current data can stall even after `seeking` clears.
        if (stalled && !retryAlignment(next, key, event, commands, "stalled")) return;
        continue;
      }
      // At its end: `ended`, or within the deadband of its duration (a clamped seek
      // can stop a frame short without reporting `ended`). An exhausted track stays
      // paused, so this comes before the playing claim's running check.
      const duration = sidecarDuration(instance, sample);
      const atEnd = Boolean(sample.ended)
        || (duration !== null && Number(sample.currentTime) >= duration - AUDIO_ALIGN_PAUSED_DEADBAND_S);
      if (atEnd && sidecarExhausted(instance, sample, playhead)) {
        instance.alignment = null;
        instance.settled = true;
        continue;
      }
      if (alignment.kind === "playing" && sample.paused) {
        // Not running yet; a playing claim whose start stalls is retried.
        if (stalled && !retryAlignment(next, key, event, commands, "stalled")) return;
        continue;
      }
      const error = Number(sample.currentTime) - playhead;
      if (!Number.isFinite(error)) continue;
      let tolerance = AUDIO_ALIGN_PAUSED_DEADBAND_S;
      if (alignment.kind === "playing") {
        tolerance = AUDIO_ALIGN_PLAYING_TOLERANCE_S;
        if (!alignment.measured) {
          // Learn this instance's lead from where its seek landed, once per seek.
          const rate = next.transport.rate || 1;
          const step = Math.max(-AUDIO_ALIGN_LEAD_STEP_MAX_S, Math.min(AUDIO_ALIGN_LEAD_STEP_MAX_S, error / rate));
          instance.seekLead = Math.max(0, Math.min(AUDIO_ALIGN_LEAD_MAX_S,
            seekLeadOf(instance) - AUDIO_ALIGN_LEAD_ALPHA * step));
          alignment.measured = true;
        }
      }
      if (Math.abs(error) <= tolerance) {
        instance.alignment = null;
        instance.settled = true;
        instance.playRetried = false;
      } else if (own && !retryAlignment(next, key, event, commands, "could not align")) {
        return;
      }
    }
  };

  // Observation only: an aligned sidecar that has drifted is claimed (muted) before
  // it is re-seeked, and one that stopped or started against the transport follows.
  const checkAlignedDrift = (next, event, firstNewClaimId, commands) => {
    const video = event && event.video;
    if (!video || next.transport.videoSeeking || video.seeking) return;
    if (!(Number(video.readyState) >= MEDIA_HAVE_METADATA)) return;
    const playhead = sampledPlayhead(event, next);
    for (const key of alignableKeys(next)) {
      const instance = next.instances[key];
      // A prepared instance that has never aligned is planned, not drift-checked.
      if (instance.alignment || (instance.role === "pending" && !instance.settled)) continue;
      const sample = sidecarSample(event, key);
      if (!sample || sample.seeking || !(Number(sample.readyState) >= MEDIA_HAVE_CURRENT_DATA)) continue;
      if (sidecarExhausted(instance, sample, playhead)) continue;
      if (sample.ended) {
        // It ran out a little ahead of the playhead; play() would restart it from 0.
        // Re-plan it (seek, then play) while the playhead is still inside it.
        if (next.transport.playing) planAlignment(next, key, event, commands);
        continue;
      }
      const trigger = next.transport.playing ? AUDIO_ALIGN_DRIFT_TRIGGER_S : AUDIO_ALIGN_PAUSED_DEADBAND_S;
      if (Math.abs(Number(sample.currentTime) - playhead) > trigger) {
        planAlignment(next, key, event, commands);
      } else if (next.transport.playing && sample.paused) {
        issuePlay(next, key, commands);
      } else if (!next.transport.playing && !sample.paused) {
        commands.push({ type: "pause", key });
      }
    }
  };

  // A play, pause or rate change that changes the transport: outstanding claims are
  // re-planned for the new transport (fresh claimId, retries reset), aligned
  // sidecars follow.
  const applyTransportChange = (next, event, commands) => {
    const playhead = sampledPlayhead(event, next);
    for (const key of alignableKeys(next)) {
      const instance = next.instances[key];
      const sample = sidecarSample(event, key);
      // A prepared instance that has never aligned gets its one initial claim from
      // planPendingClaims, not a play or pause here.
      if (instance.role === "pending" && !instance.settled && !instance.alignment) continue;
      // A user transport change restores the one play-rejection retry.
      instance.playRetried = false;
      if (instance.alignment) {
        planAlignment(next, key, event, commands);
      } else if (next.transport.playing && sample && sample.ended && !sidecarExhausted(instance, sample, playhead)) {
        // play() on an ended element restarts it from 0: seek it back first.
        planAlignment(next, key, event, commands);
      } else if (next.transport.playing) {
        commands.push({ type: "setRate", key, rate: next.transport.rate });
        if (!sidecarExhausted(instance, sample, playhead)) issuePlay(next, key, commands);
      } else {
        const time = Number(sample && sample.currentTime);
        if (Number.isFinite(time) && Math.abs(time - playhead) > AUDIO_ALIGN_PAUSED_DEADBAND_S
          && !sidecarExhausted(instance, sample, playhead)) {
          planAlignment(next, key, event, commands);
        } else {
          commands.push({ type: "pause", key });
        }
      }
    }
  };

  // A ready prepared instance that has never been claimed is planned for the
  // current transport (claims wait for `videoSeeked` while the video seeks).
  const planPendingClaims = (next, event, commands) => {
    if (next.transport.videoSeeking) return;
    for (const [key, instance] of Object.entries(next.instances)) {
      if (instance.role === "pending" && requestOwns(next, key) && instance.ready && !instance.settled && !instance.alignment) {
        planAlignment(next, key, event, commands);
      }
    }
  };

  // D3: the prepared set is promoted only when every instance has aligned with
  // evidence, and the live samples still agree at this moment (nothing seeking, on
  // the playhead, running while playing), with the video settled. The previous set
  // plays until this atomic swap; nothing is unmuted mid-seek.
  const tryPromoteRequest = (next, event, commands) => {
    const request = next.request;
    if (!request || request.phase !== "aligning" || request.keys.length === 0) return;
    const video = event && event.video;
    if (!video || next.transport.videoSeeking || video.seeking) return;
    if (!(Number(video.readyState) >= MEDIA_HAVE_METADATA)) return;
    const playhead = sampledPlayhead(event, next);
    for (const key of request.keys) {
      const instance = next.instances[key];
      if (!instance || instance.role !== "pending" || !instance.ready || !instance.settled || instance.alignment) return;
      const sample = sidecarSample(event, key);
      if (!sample || sample.seeking || !(Number(sample.readyState) >= MEDIA_HAVE_CURRENT_DATA)) return;
      if (sidecarExhausted(instance, sample, playhead)) continue;
      const error = Math.abs(Number(sample.currentTime) - playhead);
      if (!Number.isFinite(error)) return;
      if (next.transport.playing) {
        if (sample.paused || error > AUDIO_ALIGN_DRIFT_TRIGGER_S) return;
      } else if (error > AUDIO_ALIGN_PAUSED_DEADBAND_S) {
        return;
      }
    }
    disposeActiveSet(next, commands);
    for (const key of request.keys) next.instances[key].role = "active";
    next.mode = "sidecars";
    next.activeSelection = { trackIds: [...request.trackIds], selectionKey: request.selectionKey };
    next.request = null;
    commands.push({
      type: "report",
      kind: "selectionApplied",
      mode: "sidecars",
      trackIds: [...request.trackIds],
      selectionKey: request.selectionKey,
    });
  };

  const unchangedAudioOutput = (state, report = null) => ({
    state,
    commands: report ? [{ type: "report", kind: "audio-output", detail: report }] : [],
  });

  const reduceAudioOutputEvent = (state, event) => {
    const type = event && event.type;
    if (type === "setOutput") {
      // The mode belongs to the reducer (selection, promotion, rollback); setOutput
      // only carries it in legacy callers and tests.
      const next = copyAudioOutputState(state);
      if (AUDIO_OUTPUT_MODES.includes(event.mode)) next.mode = event.mode;
      next.userMuted = Boolean(event.userMuted);
      next.volume = event.volume;
      return { state: next, commands: [] };
    }
    if (type === "register") {
      if (Object.prototype.hasOwnProperty.call(state.instances, event.key)) {
        return unchangedAudioOutput(state, `duplicate audio sidecar key ${event.key}`);
      }
      const next = copyAudioOutputState(state);
      next.instances[event.key] = {
        trackId: event.trackId,
        path: event.path,
        role: "pending",
        ready: false,
        duration: null,
        seekLead: AUDIO_ALIGN_SEEK_LEAD_SEED_S,
        alignment: null,
        lastPlayId: 0,
        playRetried: false,
        settled: false,
        requestId: null,
      };
      return { state: next, commands: [] };
    }
    if (type === "selectTracks") {
      // `kind` comes from the DOM's pure selection helpers. A selection for another
      // source is stale; a repeat of the live request is a no-op.
      if (!state.source.clipPath || event.clipPath !== state.source.clipPath
        || event.sourceGeneration !== state.source.generation) {
        return unchangedAudioOutput(state);
      }
      if (event.kind === "sidecars" && state.request && state.request.selectionKey === event.selectionKey) {
        return unchangedAudioOutput(state);
      }
      const next = copyAudioOutputState(state);
      const commands = [];
      const applied = (mode) => ({
        type: "report",
        kind: "selectionApplied",
        mode,
        trackIds: [...(event.trackIds || [])],
        selectionKey: event.selectionKey,
      });
      if (event.kind === "muted" || event.kind === "direct") {
        discardRequest(next, commands);
        disposeActiveSet(next, commands);
        next.mode = event.kind;
        commands.push(applied(event.kind));
        return { state: next, commands };
      }
      if (next.mode === "sidecars" && next.activeSelection
        && next.activeSelection.selectionKey === event.selectionKey) {
        discardRequest(next, commands);
        commands.push(applied("sidecars"));
        return { state: next, commands };
      }
      discardRequest(next, commands);
      next.request = {
        id: next.nextRequestId,
        clipPath: event.clipPath,
        sourceGeneration: event.sourceGeneration,
        trackIds: [...(event.trackIds || [])],
        selectionKey: event.selectionKey,
        phase: "preparing",
        started: false,
        keys: [],
      };
      next.nextRequestId += 1;
      startPrepareIfIdle(next, commands);
      return { state: next, commands };
    }
    if (type === "prepareFinished" || type === "prepareFailed") {
      const next = copyAudioOutputState(state);
      const commands = [];
      if (next.prep.inFlight === event.requestId) next.prep.inFlight = null;
      const request = next.request;
      // A result for a request that is no longer current creates nothing and reports
      // nothing (no element exists for it yet, so nothing needs disposing).
      if (request && request.id === event.requestId && request.phase === "preparing" && requestIsCurrent(next, request)) {
        if (type === "prepareFailed") {
          if (event.kind === "ffmpeg-missing") {
            discardRequest(next, commands);
            commands.push(audioFailureReport(next, "ffmpegMissing", {
              trackIds: [...request.trackIds],
              selectionKey: request.selectionKey,
            }));
          } else {
            failRequest(next, commands, String(event.error));
          }
        } else {
          // `files`, not `sidecars`: every event's `sidecars` field is the executor's
          // live samples.
          const sidecars = Array.isArray(event.files) ? event.files : [];
          if (sidecars.length === 0) {
            failRequest(next, commands, "no audio sidecars were prepared");
          } else {
            for (const sidecar of sidecars) {
              const key = `sidecar-${next.nextKey}`;
              next.nextKey += 1;
              next.instances[key] = {
                trackId: sidecar.trackId,
                path: sidecar.path,
                role: "pending",
                ready: false,
                duration: null,
                seekLead: AUDIO_ALIGN_SEEK_LEAD_SEED_S,
                alignment: null,
                lastPlayId: 0,
                playRetried: false,
                settled: false,
                requestId: request.id,
              };
              request.keys.push(key);
              commands.push({ type: "create", key, trackId: sidecar.trackId, path: sidecar.path });
            }
            request.phase = "aligning";
          }
        }
      }
      startPrepareIfIdle(next, commands);
      return { state: next, commands };
    }
    if (type === "instanceFailed") {
      // Late errors from disposed elements (dispose clears `src`) are ignored.
      if (!state.instances[event.key]) return unchangedAudioOutput(state);
      const next = copyAudioOutputState(state);
      const commands = [];
      failInstance(next, event.key, commands, `could not load audio track ${state.instances[event.key].trackId}`);
      return { state: next, commands };
    }
    if (type === "instanceReady") {
      // Late callbacks for disposed elements are normal and ignored.
      const instance = state.instances[event.key];
      if (!instance) return unchangedAudioOutput(state);
      const duration = Number.isFinite(event.duration) ? event.duration : null;
      if (instance.ready && (duration === null || duration === instance.duration)) {
        return unchangedAudioOutput(state);
      }
      const next = copyAudioOutputState(state);
      next.instances[event.key].ready = true;
      next.instances[event.key].duration = duration;
      return { state: next, commands: [] };
    }
    if (type === "videoSeekStart") {
      // Every active ready sidecar is claimed and paused before the video's seek
      // starts; the claims are started for the transport on `videoSeeked`.
      const next = copyAudioOutputState(state);
      const commands = [];
      next.transport.videoSeeking = true;
      const target = Number(event.target);
      next.transport.seekTarget = Number.isFinite(target) ? target : null;
      for (const key of alignableKeys(next)) {
        claimAlignment(next, key, "held", next.transport.seekTarget);
        commands.push({ type: "pause", key });
      }
      return { state: next, commands };
    }
    if (type === "videoSeeked") {
      const next = copyAudioOutputState(state);
      const commands = [];
      startAlignmentClaims(next, event, commands);
      return { state: next, commands };
    }
    if (type === "videoPlay" || type === "videoPause") {
      const playing = type === "videoPlay";
      // A transport event that changes nothing is a no-op, so duplicate DOM events
      // cannot starve a claim.
      if (state.transport && state.transport.playing === playing) return unchangedAudioOutput(state);
      const next = copyAudioOutputState(state);
      const commands = [];
      next.transport.playing = playing;
      // While the video seeks, claims wait for `videoSeeked`.
      if (!next.transport.videoSeeking) applyTransportChange(next, event, commands);
      return { state: next, commands };
    }
    if (type === "videoRate") {
      const value = Number(event.rate);
      const rate = Number.isFinite(value) && value > 0 ? value : 1;
      if (state.transport && state.transport.rate === rate) return unchangedAudioOutput(state);
      const next = copyAudioOutputState(state);
      const commands = [];
      next.transport.rate = rate;
      // While the video seeks, claims wait for `videoSeeked`.
      if (next.transport.videoSeeking) return { state: next, commands };
      for (const key of alignableKeys(next)) {
        const instance = next.instances[key];
        if (instance.role === "pending" && !instance.settled && !instance.alignment) continue;
        if (instance.alignment) planAlignment(next, key, event, commands);
        else commands.push({ type: "setRate", key, rate });
      }
      return { state: next, commands };
    }
    if (type === "playRejected") {
      // Our own pause or seek aborting a pending play() is normal, and a rejection of
      // an earlier play is stale. A real rejection retries once, then rolls back.
      const instance = state.instances[event.key];
      // A rejection that arrives after the user paused is moot: nothing should play.
      if (!instance || (instance.role !== "active" && instance.role !== "pending") || event.playId !== instance.lastPlayId
        || event.errorName === "AbortError" || !(state.transport && state.transport.playing)) {
        return unchangedAudioOutput(state);
      }
      const next = copyAudioOutputState(state);
      const commands = [];
      if (next.instances[event.key].playRetried) {
        failInstance(next, event.key, commands, `audio sidecar ${event.key} could not play (${event.errorName})`);
        return { state: next, commands };
      }
      next.instances[event.key].playRetried = true;
      if (!next.transport.videoSeeking) {
        const retries = next.instances[event.key].alignment ? next.instances[event.key].alignment.retries : 0;
        planAlignment(next, event.key, event, commands, retries);
      }
      return { state: next, commands };
    }
    if (type === "sourceChanged") {
      const next = copyAudioOutputState(state);
      const rate = Number(event.video && event.video.rate);
      next.transport = {
        ...createAudioOutputState().transport,
        rate: Number.isFinite(rate) && rate > 0 ? rate : next.transport.rate,
      };
      // The active set and the current request belong to the old source: they are
      // disposed, never unmuted by dropping their claims. A preparation in flight
      // survives (a native invoke cannot be cancelled); its result is stale on arrival.
      const commands = [];
      if (event.clipPath !== undefined) {
        next.source = { clipPath: event.clipPath, generation: event.sourceGeneration };
      }
      discardRequest(next, commands);
      disposeActiveSet(next, commands);
      if (next.mode === "sidecars") next.mode = "direct";
      return { state: next, commands };
    }
    if (type === "snapshot" || type === "driftTick" || type === "videoMetadata") {
      return { state: copyAudioOutputState(state), commands: [] };
    }
    if (type === "promote") {
      const keys = Array.isArray(event.keys) ? event.keys : [];
      const promotable = keys.length > 0 && keys.every((key) => (
        state.instances[key] && state.instances[key].role === "pending"
      ));
      if (!promotable) return unchangedAudioOutput(state, "promote names an unknown or non-pending sidecar");
      const next = copyAudioOutputState(state);
      const commands = [];
      disposeActiveSet(next, commands);
      for (const key of keys) next.instances[key].role = "active";
      next.mode = "sidecars";
      return { state: next, commands };
    }
    if (type === "discard") {
      // Only prepared, never-promoted instances; the active set leaves through
      // `promote` or `clearSidecars`.
      const keys = [...new Set(Array.isArray(event.keys) ? event.keys : [])]
        .filter((key) => state.instances[key] && state.instances[key].role === "pending");
      if (keys.length === 0) return unchangedAudioOutput(state);
      const next = copyAudioOutputState(state);
      for (const key of keys) delete next.instances[key];
      return { state: next, commands: keys.map((key) => ({ type: "dispose", key })) };
    }
    if (type === "clearSidecars") {
      // Lifecycle clears (close, suspend, release) cancel the request as well.
      const next = copyAudioOutputState(state);
      const commands = [];
      discardRequest(next, commands);
      disposeActiveSet(next, commands);
      if (AUDIO_OUTPUT_MODES.includes(event.mode)) next.mode = event.mode;
      return { state: next, commands };
    }
    return unchangedAudioOutput(state, `unknown audio output event ${String(type)}`);
  };

  const audioOutputReduce = (state, event) => {
    const firstNewClaimId = (state && state.nextClaimId) || 1;
    const type = event && event.type;
    if (!event || (!event.video && !event.sidecars)) return reduceAudioOutputEvent(state, event);
    let current = state;
    const preCommands = [];
    // An element the sample shows playable is ready even if its `canplay` was missed.
    const promotedReady = Object.keys(current.instances).filter((key) => {
      const sample = sidecarSample(event, key);
      return !current.instances[key].ready && sample && Number(sample.readyState) >= 3;
    });
    if (promotedReady.length) {
      current = copyAudioOutputState(current);
      for (const key of promotedReady) {
        current.instances[key].ready = true;
        const duration = Number(sidecarSample(event, key).duration);
        if (Number.isFinite(duration)) current.instances[key].duration = duration;
      }
    }
    // A seek the gate did not see (play() on an ended video seeks to 0 with no JS
    // assignment, and its `play` can be handled before its `seeking`) enters the
    // gate before this event is applied, so nothing is played or unmuted against it.
    if (event.video && event.video.seeking === true && !(current.transport && current.transport.videoSeeking)
      && type !== "videoSeekStart" && type !== "sourceChanged") {
      const entered = reduceAudioOutputEvent(current, {
        type: "videoSeekStart",
        target: sampledPlayhead(event, current),
      });
      current = entered.state;
      preCommands.push(...entered.commands);
    }
    const base = reduceAudioOutputEvent(current, event);
    // A duplicate canplay can still be evidence for an outstanding claim.
    if (type === "instanceReady" && base.state === state && !state.transport.videoSeeking
      && !state.request && !Object.values(state.instances).some((instance) => instance.alignment)) return base;
    const next = copyAudioOutputState(base.state);
    const commands = [...preCommands, ...base.commands];
    // A missed `seeked` is recovered from evidence: a sample showing the video not
    // seeking closes the gate. `videoSeekStart` samples before its own assignment.
    if (next.transport.videoSeeking && event.video && event.video.seeking === false
      && type !== "videoSeekStart" && type !== "videoSeeked") {
      startAlignmentClaims(next, event, commands);
    }
    evaluateAlignment(next, event, firstNewClaimId, commands);
    if (type === "snapshot" || type === "driftTick" || type === "videoMetadata") {
      checkAlignedDrift(next, event, firstNewClaimId, commands);
    }
    planPendingClaims(next, event, commands);
    tryPromoteRequest(next, event, commands);
    return { state: next, commands };
  };

  // What every element should output. Only the active set can be audible; pending
  // and unknown elements are muted by construction.
  const audioOutputMap = (state) => {
    const decision = reviewAudioOutputDecision(state.mode, state.userMuted, state.volume);
    const sidecars = {};
    const videoSeeking = Boolean(state.transport && state.transport.videoSeeking);
    for (const [key, instance] of Object.entries(state.instances)) {
      const eligible = instance.role === "active" && !videoSeeking && !instance.alignment;
      sidecars[key] = {
        muted: eligible ? decision.sidecarMuted : true,
        volume: decision.volume,
      };
    }
    return { video: { muted: decision.videoMuted, volume: decision.volume }, sidecars };
  };

  const audioOutputAuditEntry = (key, from, to, context) => {
    const state = context && context.state;
    const instance = state && state.instances && state.instances[key];
    return {
      key,
      from,
      to,
      reason: context && context.reason != null ? String(context.reason) : "unknown",
      mode: state ? state.mode : null,
      role: key === "video" ? "video" : (instance ? instance.role : "removed"),
      outstanding: Boolean(instance && instance.alignment),
      videoSeeking: Boolean(state && state.transport && state.transport.videoSeeking),
    };
  };

  // Every `muted` change between two output maps, in both directions.
  const audioOutputAudit = (previousMap, nextMap, context) => {
    const entries = [];
    const record = (key, before, after) => {
      const from = before ? before.muted : undefined;
      const to = after ? after.muted : true;
      if (from === to || (from === undefined && to === true)) return;
      entries.push(audioOutputAuditEntry(key, from, to, context));
    };
    record("video", previousMap && previousMap.video, nextMap && nextMap.video);
    const keys = new Set([
      ...Object.keys((previousMap && previousMap.sidecars) || {}),
      ...Object.keys((nextMap && nextMap.sidecars) || {}),
    ]);
    for (const key of keys) {
      record(
        key,
        previousMap && previousMap.sidecars && previousMap.sidecars[key],
        nextMap && nextMap.sidecars && nextMap.sidecars[key],
      );
    }
    return entries;
  };

  // --- Encoder codec playback support (Settings) ---
  // Codecs the in-app review player may need an OS extension to decode.
  // H.264 plays in both shells; HEVC/AV1 are probed at runtime via
  // canPlayType. The mime strings name concrete profiles the muxer emits.
  const VIDEO_DECODE_PROBES = [
    { codec: "hevc", mime: 'video/mp4; codecs="hvc1.1.6.L93.B0"' },
    { codec: "av1", mime: 'video/mp4; codecs="av01.0.04M.08"' },
  ];

  const videoDecodeProbes = () => VIDEO_DECODE_PROBES.map((p) => ({ ...p }));

  // One-line caveat shown under the encoder dropdown when the selected
  // encoder's codec is not in the set the player can decode; null otherwise.
  const encoderCodecCaveat = (codecKey, decodableCodecs) => {
    if (!codecKey || codecKey === "h264") return null;
    if ((decodableCodecs || []).includes(codecKey)) return null;
    const name =
      codecKey === "hevc" ? "HEVC" : codecKey === "av1" ? "AV1" : String(codecKey).toUpperCase();
    return `${name} may not play in the in-app review player on this PC. The clip still records and opens in other players.`;
  };

  return {
    MIN_TRIM_GAP_S,
    MARKER_EPSILON_S,
    OVERLAY_HIDE_MS,
    MIN_VIEW_SPAN_S,
    DEFAULT_FOLLOW_MODE,
    SNAP_THRESHOLD_PX,
    DEFAULT_FINE_STEP_S,
    QUICK_TRIM_WINDOW_S,
    overlayVisible,
    videoDecodeProbes,
    encoderCodecCaveat,
    fmtBytes,
    fmtMegabytes,
    fmtLibraryStorageUsage,
    sameClipPath,
    shouldPreloadGroupMember,
    clipFileLabel,
    cloudLibraryEntries,
    fmtDur,
    fmtTenths,
    fmtAgo,
    settingDurationLabel,
    replaySizeSummary,
    recordingQualityPreset,
    recordingQualitySummary,
    normalizeVideoRateControl,
    rateControlSummary,
    qualityIndexForBitrate,
    qualityIndexForId,
    smoothnessPreset,
    smoothnessIndexForFps,
    outputResolutionOption,
    captureSourceLabel,
    captureSelectionValue,
    captureSettingsForSelection,
    clampTime,
    createLogicalSeekState,
    beginLogicalSeek,
    reconcileImmediateSeek,
    requestLogicalSeek,
    beginSourceAssignment,
    metadataSeekDecision,
    seekedDecision,
    logicalPlaybackTime,
    relativeSeekTarget,
    percentFor,
    timelineTime,
    percentForView,
    playheadPaintDelayMs,
    timelineTimeView,
    clampView,
    zoomView,
    panView,
    edgePanView,
    viewForRange,
    followView,
    snapTime,
    snapCandidates,
    frameStep,
    editPoints,
    resolveTrim,
    quickTrimRange,
    trimEntryRange,
    trimEntryWithBound,
    metadataDurationPlan,
    markerTimeS,
    clusterTimelineMarkers,
    reviewClipMetaText,
    exportSuccessText,
    markerClusterRank,
    markerTooltipText,
    markerClusterTooltipLines,
    trimPlaybackStopTime,
    trimDrag,
    slideTrim,
    trimSummary,
    nextMarker,
    prevMarker,
    markerSummary,
    playBlocks,
    playRailItem,
    playExportRange,
    playSummary,
    playResultSummary,
    normalizedPlays,
    playActiveIndex,
    gameEventActiveIndex,
    defaultAudioTrackIds,
    directPlaybackAudioTrackIds,
    selectedReviewAudioTrackIds,
    reviewSelectionNeedsPreview,
    reviewAudioTrackRowState,
    applyReviewAudioTrackToggle,
    reviewAudioTrackSelectedRowCount,
    selectedAudioTrackIds,
    selectionNeedsPreview,
    audioTrackRowState,
    applyAudioTrackToggle,
    audioTrackSelectedRowCount,
    markerStyle,
    markerCategoryFor,
    markerDigest,
    filterTimelineMarkers,
    timelineMarkerOptions,
    ownObjectValue,
    markerKindConfig,
    safeMarkerImage,
    normalizeGameReviewSettings,
    reviewMatchEventMarkers,
    reviewTimelineMarkers,
    isBookmarkMarker,
    bookmarkMarkers,
    withBookmarks,
    playerSummaryLabel,
    comboAt,
    comboCastBlock,
    comboCastWindow,
    comboTile,
    playerSummaryFields,
    resolveMetadataGroups,
    resolveGalleryCard,
    galleryCardPreview,
    gameEventRailItem,
    resolveReviewRail,
    rulerMarks,
    rulerMarksRange,
    sessionGroups,
    formatClipTitle,
    clipKind,
    keyIntent,
    keyDefersToFocusedControl,
    hotkeyFromKeyEvent,
    hotkeyFromMouseEvent,
    displayBounds,
    displayMapLayout,
    displayMapHeight,
    regionForDisplay,
    clampRegionToDisplay,
    alignRegion,
    reviewAudioOutputDecision,
    createAudioOutputState,
    audioOutputReduce,
    audioOutputMap,
    audioOutputAuditEntry,
    audioOutputAudit,
    createPluginStatusState,
    applyPluginStatusSnapshot,
    safeExternalHttpsUrl,
    imageProxyUrl,
    isHostImageProxyUrl,
    isInstalledImageProducer,
    clipImageScope,
    clipImageProxyMode,
    clipImageProxy,
    resolveImageRef,
    safePluginImageUrl,
    pluginSummaryCardPreview,
    pluginReviewMarkers,
    pluginMarkerSublabel,
    pluginReviewIntervals,
    pluginMetadataFields,
  };
})();

globalThis.PlayerCore = PlayerCore;
