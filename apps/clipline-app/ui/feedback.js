// One alert surface for app-wide errors. Inline form errors stay with the form.
const ERROR_TOAST_MS = 12000;
let visibleErrorSource = "";
let errorToastTimer = 0;

function showEncoderTimeout({ title, message }) {
  setError("", {
    message: `${title}. ${message}`,
    action: {
      label: "Recording settings",
      run: () => openSettingsTab("settings-tab-recording", { scrollTo: "set-encoder" }),
    },
  });
}

function showMatchRecordingProblem({ title, message }) {
  setError("", {
    message: `${title}. ${message}`,
    action: { label: "Game settings", run: () => openSettingsTab("settings-tab-games") },
  });
}

function explainError(detail) {
  if (/^(?:Connect Clipline Cloud before uploading\.|Clip name cannot be empty\.|You can add up to \d+ playback sources\.|Choose a specific output device before adding another source\.|No additional playback devices are available\.|Clipline couldn’t check every clip, so it kept this folder\. Try again\.)$/.test(detail)) {
    return { message: detail };
  }
  if (/storage quota|disk full|not enough (?:free )?disk space|os error 112/i.test(detail)) {
    return {
      message: detail.startsWith("Replay not saved.") ? detail : "There isn’t enough room to finish this action.",
      action: { label: "Storage settings", run: openStorageSettings },
    };
  }
  if (/clip no longer exists|os error [23]\b|the system cannot find the (?:file|path)/i.test(detail)) {
    return { message: "Clipline couldn’t find a file it needs. Check that it’s still in the same folder." };
  }
  if (/being uploaded|sharing violation|used by another process|os error 32/i.test(detail)) {
    return { message: "The file is in use. Try again when it’s available." };
  }
  if (/access (?:is )?denied|permission denied|os error 5\b/i.test(detail)) {
    return { message: "Windows blocked access to a file or folder Clipline needs." };
  }
  if (/ffmpeg.*(?:not found|unavailable|not available|not installed)/i.test(detail)) {
    return { message: "This action needs Clipline’s optional FFmpeg component." };
  }
  if (/timed out|connection refused|dns error|error sending request/i.test(detail)) {
    return { message: "Clipline couldn’t reach the service. Check your connection and try again." };
  }
  return { message: "Clipline couldn’t complete the action." };
}

// The toast lives in the page, which a modal <dialog> covers (top layer + inert),
// so an error raised while one is open would sit invisible behind the scrim and
// expire unread. Mirror it inside the dialog instead, with the same message,
// raw Details and action, and keep it until the dialog closes or the error clears.
function openModalDialog() {
  if (typeof document === "undefined" || typeof document.querySelectorAll !== "function") return null;
  const open = [...document.querySelectorAll("dialog[open]")];
  return open.length ? open[open.length - 1] : null;
}

function removeDialogErrors() {
  if (typeof document === "undefined" || typeof document.querySelectorAll !== "function") return;
  for (const el of document.querySelectorAll(".dialog-error")) el.remove();
}

function showDialogError(dialog, { message, detail, action }) {
  removeDialogErrors();
  const box = document.createElement("div");
  box.className = "dialog-error";
  box.setAttribute("role", "alert");
  const row = document.createElement("div");
  row.className = "dialog-error-row";
  const text = document.createElement("span");
  text.textContent = message;
  row.append(text);
  if (action) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = action.label;
    button.addEventListener("click", () => {
      clearError();
      action.run();
    });
    row.append(button);
  }
  box.append(row);
  if (detail && detail !== message) {
    const details = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "Details";
    const raw = document.createElement("div");
    raw.className = "dialog-error-detail";
    raw.textContent = detail;
    details.append(summary, raw);
    box.append(details);
  }
  dialog.append(box);
}

function clearError(source) {
  if (!visibleErrorSource || (source && visibleErrorSource !== source)) return;
  removeDialogErrors();
  window.clearTimeout(errorToastTimer);
  visibleErrorSource = "";
  $("error-toast").hidden = true;
  $("error").textContent = "";
  $("error-detail").textContent = "";
  $("error-action").onclick = null;
}

function expireErrorToast() {
  // A dialog-held error stays until the dialog closes (see the close listener).
  if ($("error-toast").matches(":hover, :focus-within") || openModalDialog()) {
    errorToastTimer = window.setTimeout(expireErrorToast, ERROR_TOAST_MS);
    return;
  }
  clearError();
}

function setError(raw, { message, action, source = "app" } = {}) {
  const detail = String(raw ?? "").trim();
  if (!detail && !message) {
    clearError();
    return;
  }
  window.clearTimeout(errorToastTimer);
  const explanation = message ? { message } : explainError(detail);
  action ||= explanation.action;
  visibleErrorSource = source;
  $("error-details").open = false;
  $("error-details").hidden = !detail || detail === explanation.message;
  $("error-detail").textContent = detail;
  const button = $("error-action");
  button.hidden = !action;
  button.textContent = action?.label || "";
  button.onclick = action ? () => {
    clearError();
    action.run();
  } : null;
  $("error-dismiss").onclick = () => clearError();
  $("error-toast").hidden = false;
  $("error").textContent = explanation.message;
  errorToastTimer = window.setTimeout(expireErrorToast, ERROR_TOAST_MS);
  const dialog = openModalDialog();
  if (dialog) showDialogError(dialog, { message: explanation.message, detail, action });
}

// The toast stack overlays the content cell. Pick where it floats from the
// active view's measured edges (viewport px): above the gallery's pagination
// bar, or under the review header so it never sits on the transport or
// timeline. With the settings popup open it uses the bottom gutter.
const APP_STATUS_GAP_PX = 8;
const APP_STATUS_EDGE_PX = 12;
function appStatusPlacement({ mainTop, mainBottom, settingsOpen = false, reviewHeadBottom = null, paginationTop = null }) {
  if (settingsOpen) return { anchor: "bottom", offset: APP_STATUS_EDGE_PX };
  if (Number.isFinite(reviewHeadBottom)) {
    return { anchor: "top", offset: Math.max(APP_STATUS_EDGE_PX, reviewHeadBottom - mainTop + APP_STATUS_GAP_PX) };
  }
  if (Number.isFinite(paginationTop)) {
    return { anchor: "bottom", offset: Math.max(APP_STATUS_EDGE_PX, mainBottom - paginationTop + APP_STATUS_GAP_PX) };
  }
  return { anchor: "bottom", offset: APP_STATUS_EDGE_PX };
}

function placeAppStatus() {
  const status = document.getElementById("app-status");
  const main = document.querySelector("main.review");
  if (!status || !main) return;
  const shown = (el) => !!el && !el.hidden && el.getClientRects().length > 0;
  const review = document.getElementById("review-viewer");
  const head = review && review.querySelector(".review-head");
  const pagination = document.getElementById("gallery-pagination");
  const rect = main.getBoundingClientRect();
  const place = appStatusPlacement({
    mainTop: rect.top,
    mainBottom: rect.bottom,
    settingsOpen: shown(document.getElementById("settings-page")),
    reviewHeadBottom: shown(review) && head ? head.getBoundingClientRect().bottom : null,
    paginationTop: shown(pagination) ? pagination.getBoundingClientRect().top : null,
  });
  if (status.dataset.anchor !== place.anchor) status.dataset.anchor = place.anchor;
  const offset = `${Math.round(place.offset)}px`;
  if (status.style.getPropertyValue("--app-status-offset") !== offset) {
    status.style.setProperty("--app-status-offset", offset);
  }
}

// Re-place on view switches (hidden toggles), on layout changes of the edges
// it anchors to, and whenever a toast appears.
if (typeof document !== "undefined" && typeof MutationObserver === "function") {
  const watch = () => {
    let queued = false;
    const schedule = () => {
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; placeAppStatus(); });
    };
    const views = ["gallery-view", "review-viewer", "settings-page", "gallery-pagination"]
      .map((id) => document.getElementById(id)).filter(Boolean);
    const hidden = new MutationObserver(schedule);
    views.forEach((el) => hidden.observe(el, { attributes: true, attributeFilter: ["hidden"] }));
    const status = document.getElementById("app-status");
    if (status) new MutationObserver(schedule).observe(status, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["hidden"] });
    if (typeof ResizeObserver === "function") {
      const resize = new ResizeObserver(schedule);
      const head = document.querySelector("#review-viewer .review-head");
      [document.querySelector("main.review"), head, document.getElementById("gallery-pagination")]
        .filter(Boolean).forEach((el) => resize.observe(el));
    }
    schedule();
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", watch, { once: true });
  else watch();
}

// When the dialog that held an error closes, drop the inline copy and give the
// page toast a full lifetime, so Details can still be opened afterwards.
if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
  document.addEventListener("close", (event) => {
    if (!event.target || event.target.tagName !== "DIALOG") return;
    removeDialogErrors();
    if (!visibleErrorSource) return;
    window.clearTimeout(errorToastTimer);
    errorToastTimer = window.setTimeout(expireErrorToast, ERROR_TOAST_MS);
  }, true);
}
