//! WebView2 settings and memory-usage target level (ddoc §14: background footprint).
//!
//! `SetIsVisible(false)` stops the view being drawn but leaves most of its
//! memory resident. `MemoryUsageTargetLevel::Low` is the documented lever for
//! shrinking an *inactive* WebView, and unlike `TrySuspend` it keeps scripts and
//! network connections running — the tray-hidden window still handles events and
//! the Save Replay hotkey.
//!
//! Microsoft's guidance is to use `Low`/`Normal` **or** `Suspend`/`Resume`, never
//! mixed. For memory management this module uses the target level.

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Controller, ICoreWebView2Settings4, ICoreWebView2Settings5, ICoreWebView2Settings6,
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows_core::Interface;
use windows_core::HRESULT;

/// `E_NOINTERFACE` — the runtime does not implement the requested interface.
const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002u32 as i32);

pub(crate) fn configure_webview_settings(controller: &ICoreWebView2Controller) -> Result<(), String> {
    // SAFETY: the caller holds a live controller on its WebView2 thread.
    // Each settings interface is obtained from that controller's CoreWebView2.
    unsafe {
        let settings = controller
            .CoreWebView2()
            .and_then(|core| core.Settings())
            .map_err(|error| format!("resolve WebView2 settings: {error}"))?;
        settings
            .SetAreDevToolsEnabled(cfg!(debug_assertions))
            .map_err(|error| format!("set WebView2 DevTools: {error}"))?;
        settings
            .SetAreDefaultContextMenusEnabled(false)
            .map_err(|error| format!("disable WebView2 context menus: {error}"))?;
        settings
            .SetIsStatusBarEnabled(false)
            .map_err(|error| format!("disable WebView2 status bar: {error}"))?;
        settings
            .SetIsBuiltInErrorPageEnabled(false)
            .map_err(|error| format!("disable WebView2 error pages: {error}"))?;

        let settings4 = match settings.cast::<ICoreWebView2Settings4>() {
            Ok(settings4) => settings4,
            Err(error) if error.code() == E_NOINTERFACE => return Ok(()),
            Err(error) => return Err(format!("cast to ICoreWebView2Settings4: {error}")),
        };
        settings4
            .SetIsGeneralAutofillEnabled(false)
            .map_err(|error| format!("disable WebView2 autofill: {error}"))?;
        settings4
            .SetIsPasswordAutosaveEnabled(false)
            .map_err(|error| format!("disable WebView2 password autosave: {error}"))?;

        let settings5 = match settings.cast::<ICoreWebView2Settings5>() {
            Ok(settings5) => settings5,
            Err(error) if error.code() == E_NOINTERFACE => return Ok(()),
            Err(error) => return Err(format!("cast to ICoreWebView2Settings5: {error}")),
        };
        settings5
            .SetIsPinchZoomEnabled(false)
            .map_err(|error| format!("disable WebView2 pinch zoom: {error}"))?;

        let settings6 = match settings.cast::<ICoreWebView2Settings6>() {
            Ok(settings6) => settings6,
            Err(error) if error.code() == E_NOINTERFACE => return Ok(()),
            Err(error) => return Err(format!("cast to ICoreWebView2Settings6: {error}")),
        };
        settings6
            .SetIsSwipeNavigationEnabled(false)
            .map_err(|error| format!("disable WebView2 swipe navigation: {error}"))?;
    }
    Ok(())
}

/// Which target level to request for a webview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemoryTarget {
    /// Hidden: let WebView2 trim what it can.
    Low,
    /// Visible: restore normal behaviour before the user sees the window.
    Normal,
}

impl MemoryTarget {
    fn level(self) -> COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL {
        match self {
            Self::Low => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            Self::Normal => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        }
    }
}

/// Request `target` on the controller's `CoreWebView2`.
///
/// Returns `Ok(false)` when the runtime predates `ICoreWebView2_19` rather than
/// treating it as a failure: an older WebView2 simply cannot do this, and it is
/// not worth surfacing to the user. Every other COM failure is reported so the
/// caller can log it.
pub(crate) fn set_memory_target(
    controller: &ICoreWebView2Controller,
    target: MemoryTarget,
) -> Result<bool, String> {
    // SAFETY: `controller` is a live COM interface owned by the caller for the
    // duration of this call. `CoreWebView2` and `SetMemoryUsageTargetLevel` are
    // both in-process calls that only borrow it.
    unsafe {
        let core = controller
            .CoreWebView2()
            .map_err(|e| format!("resolve CoreWebView2: {e}"))?;
        let versioned = match core.cast::<ICoreWebView2_19>() {
            Ok(versioned) => versioned,
            // Only "this runtime does not implement the interface" is expected
            // and silent. Any other COM failure is a real fault and must be
            // reported rather than disguised as an old runtime.
            Err(error) if error.code() == E_NOINTERFACE => return Ok(false),
            Err(error) => return Err(format!("cast to ICoreWebView2_19: {error}")),
        };
        versioned
            .SetMemoryUsageTargetLevel(target.level())
            .map_err(|e| format!("set memory usage target level: {e}"))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_visible_map_to_distinct_target_levels() {
        assert_eq!(
            MemoryTarget::Low.level(),
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        );
        assert_eq!(
            MemoryTarget::Normal.level(),
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        );
        assert_ne!(MemoryTarget::Low.level(), MemoryTarget::Normal.level());
    }
}
