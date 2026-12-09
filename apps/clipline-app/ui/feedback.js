// One alert surface for app-wide errors. Inline form errors stay with the form.
const ERROR_TOAST_MS = 12000;
let visibleErrorSource = "";
let errorToastTimer = 0;

function explainError(detail) {
  if (/^(?:Connect Clipline Cloud before uploading\.|Clip name cannot be empty\.|You can add up to \d+ playback sources\.|Choose a specific output device before adding another source\.|No additional playback devices are available\.)$/.test(detail)) {
    return { message: detail };
  }
  if (/storage quota|disk full|not enough (?:free )?disk space|os error 112/i.test(detail)) {
    return {
      message: "There isn’t enough room to finish this action.",
      action: { label: "Storage settings", run: () => {
        toggleSettings(true);
        activateSettingsTab($("settings-tab-storage"), { focus: true });
      } },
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

function clearError(source) {
  if (!visibleErrorSource || (source && visibleErrorSource !== source)) return;
  window.clearTimeout(errorToastTimer);
  visibleErrorSource = "";
  $("error-toast").hidden = true;
  $("error").textContent = "";
  $("error-detail").textContent = "";
  $("error-action").onclick = null;
}

function expireErrorToast() {
  if ($("error-toast").matches(":hover, :focus-within")) {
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
}
