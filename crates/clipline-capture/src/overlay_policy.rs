//! Neutral policy for compositing an allowlisted cursor-effects overlay
//! (YoloMouse) onto a per-window recording (#326). Only windows matching an
//! `OverlayIdentity` are ever captured: the recording gains that tool's own
//! window and nothing else from the desktop.

use std::time::{Duration, Instant};

use crate::fallback_policy::ScreenRect;

/// A tool window whose pixels belong in the recording of the game under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayIdentity {
    pub class: &'static str,
    pub title: &'static str,
    pub exe_name: &'static str,
    pub exe_aliases: &'static [&'static str],
    pub steam_app_id: u32,
}

/// YoloMouse 1.26+ draws trails, 3D cursors and Vanguard "Passive" cursors in
/// one click-through window that spans the focused game's monitor.
pub const YOLOMOUSE_OVERLAY: OverlayIdentity = OverlayIdentity {
    class: "YoloMouseClass",
    title: "YoloMouseOverlay",
    exe_name: "YoloMouse.exe",
    // YoloLauncher 1.27.1 also runs the overlay under one of these names.
    // Match whole filenames, never an arbitrary Ym* process.
    exe_aliases: &[
        "YmFurryPanda.exe", "YmFurryKoala.exe", "YmFurryKitten.exe",
        "YmLittlePanda.exe", "YmLittleKoala.exe", "YmLittleKitten.exe",
        "YmHappyPanda.exe", "YmHappyKoala.exe", "YmHappyKitten.exe",
        "YmCutePanda.exe", "YmCuteKoala.exe", "YmCuteKitten.exe",
        "YmFluffyPanda.exe", "YmFluffyKoala.exe", "YmFluffyKitten.exe",
    ],
    steam_app_id: 1_283_970,
};

/// What the window walk could read about one candidate window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayCandidate<'a> {
    pub class: &'a str,
    pub title: &'a str,
    /// `None` when the process image is unreadable, e.g. YoloMouse elevated.
    pub exe_name: Option<&'a str>,
    /// Layered and click-through (WS_EX_LAYERED | WS_EX_TRANSPARENT).
    pub click_through: bool,
    /// Visible, not minimized, and not cloaked by DWM.
    pub shown: bool,
}

impl OverlayIdentity {
    /// Whether `window` is this overlay and currently worth compositing.
    pub fn accepts(&self, window: &OverlayCandidate<'_>) -> bool {
        window.shown
            && window.click_through
            && window.class == self.class
            && window.title == self.title
            && window.exe_name.is_none_or(|exe| {
                exe.eq_ignore_ascii_case(self.exe_name)
                    || self.exe_aliases.iter().any(|alias| exe.eq_ignore_ascii_case(alias))
            })
    }
}

/// Where the overlay lands on the recorded frame: copy the `width`×`height`
/// block at (`src_x`, `src_y`) of the overlay frame to (`dst_x`, `dst_y`) of
/// the game frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayRegion {
    pub src_x: u32,
    pub src_y: u32,
    pub dst_x: u32,
    pub dst_y: u32,
    pub width: u32,
    pub height: u32,
}

/// Map the overlay onto the game frame. `overlay` and `target` are the
/// screen rects the two captured frames show; `overlay_size` and
/// `target_size` are the frames' actual pixel sizes, which can briefly lag a
/// resize. `None` when nothing of the overlay falls on the frame.
pub(crate) fn overlay_region(
    overlay: ScreenRect,
    overlay_size: (u32, u32),
    target: ScreenRect,
    target_size: (u32, u32),
) -> Option<OverlayRegion> {
    let overlay = shown_part(overlay, overlay_size)?;
    let target = shown_part(target, target_size)?;
    let left = overlay.left.max(target.left);
    let top = overlay.top.max(target.top);
    let right = overlay.right.min(target.right);
    let bottom = overlay.bottom.min(target.bottom);
    if left >= right || top >= bottom {
        return None;
    }
    let offset = |from: i32, origin: i32| u32::try_from(i64::from(from) - i64::from(origin)).ok();
    let span = |from: i32, to: i32| u32::try_from(i64::from(to) - i64::from(from)).ok();
    Some(OverlayRegion {
        src_x: offset(left, overlay.left)?,
        src_y: offset(top, overlay.top)?,
        dst_x: offset(left, target.left)?,
        dst_y: offset(top, target.top)?,
        width: span(left, right)?,
        height: span(top, bottom)?,
    })
}

/// The part of `rect` its frame actually holds: the frame's pixels start at
/// the rect's origin and may be smaller than the rect mid-resize.
fn shown_part(rect: ScreenRect, (width, height): (u32, u32)) -> Option<ScreenRect> {
    let clamp = |start: i32, end: i32, len: u32| {
        let end = i64::from(end).min(i64::from(start) + i64::from(len));
        i32::try_from(end).ok().filter(|&end| end > start)
    };
    Some(ScreenRect {
        left: rect.left,
        top: rect.top,
        right: clamp(rect.left, rect.right, width)?,
        bottom: clamp(rect.top, rect.bottom, height)?,
    })
}

/// What the capture should do after one poll for the overlay window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverlayAction {
    None,
    /// Open a session on this window, closing any current one first.
    Attach(isize),
    /// Close the current session; the overlay is gone.
    Detach,
}

/// After a failed attach, wait this long before retrying the same window.
pub(crate) const ATTACH_RETRY: Duration = Duration::from_secs(5);

/// Attach/detach decisions from periodic "which overlay window is shown"
/// polls. The caller reports each attach result back.
#[derive(Debug, Default)]
pub(crate) struct OverlayTracker {
    attached: Option<isize>,
    failed: Option<(isize, Instant)>,
}

impl OverlayTracker {
    pub(crate) fn on_poll(&mut self, found: Option<isize>, now: Instant) -> OverlayAction {
        match (found, self.attached) {
            (None, Some(_)) => {
                self.attached = None;
                OverlayAction::Detach
            }
            (None, None) => OverlayAction::None,
            (Some(hwnd), Some(current)) if hwnd == current => OverlayAction::None,
            (Some(hwnd), _) => {
                let backing_off = self.failed.is_some_and(|(failed, at)| {
                    failed == hwnd && now.saturating_duration_since(at) < ATTACH_RETRY
                });
                if backing_off {
                    OverlayAction::None
                } else {
                    OverlayAction::Attach(hwnd)
                }
            }
        }
    }

    pub(crate) fn attached(&mut self, hwnd: isize) {
        self.attached = Some(hwnd);
        self.failed = None;
    }

    pub(crate) fn attach_failed(&mut self, hwnd: isize, now: Instant) {
        self.attached = None;
        self.failed = Some((hwnd, now));
    }

    /// The session ended on its own (the captured window closed).
    pub(crate) fn detached(&mut self) {
        self.attached = None;
    }
}

/// Smallest step between two emitted frames, matching the recorder cadence's.
pub(crate) const MIN_PTS_STEP_S: f64 = 1e-4;

/// Keep emitted timestamps strictly increasing. A recomposed frame is stamped
/// "now", so a game frame captured just before it but read just after would
/// otherwise go backwards.
pub(crate) fn monotonic_pts(last: Option<f64>, pts_s: f64) -> f64 {
    match last {
        Some(last) if pts_s <= last => last + MIN_PTS_STEP_S,
        _ => pts_s,
    }
}

/// CPU reference for the GPU blend: premultiplied "over" on BGRA8,
/// `dst = src + dst·(1 − src.a)`, rounded to nearest. The output alpha is
/// irrelevant to the encoder and is left as the game's.
#[cfg(test)]
pub(crate) fn blend_premultiplied(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let keep = 255 - u32::from(src[3]);
    let channel = |i: usize| {
        let under = (u32::from(dst[i]) * keep + 127) / 255;
        (u32::from(src[i]) + under).min(255) as u8
    };
    [channel(0), channel(1), channel(2), dst[3]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> ScreenRect {
        ScreenRect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn yolomouse() -> OverlayCandidate<'static> {
        OverlayCandidate {
            class: "YoloMouseClass",
            title: "YoloMouseOverlay",
            exe_name: Some("YoloMouse.exe"),
            click_through: true,
            shown: true,
        }
    }

    #[test]
    fn accepts_the_live_yolomouse_overlay() {
        assert!(YOLOMOUSE_OVERLAY.accepts(&yolomouse()));
    }

    #[test]
    fn accepts_yolomouse_launcher_names_only_on_the_real_overlay() {
        for adjective in ["Furry", "Little", "Happy", "Cute", "Fluffy"] {
            for animal in ["Panda", "Koala", "Kitten"] {
                let exe = format!("Ym{adjective}{animal}.exe");
                let window = OverlayCandidate {
                    exe_name: Some(&exe),
                    ..yolomouse()
                };
                assert!(YOLOMOUSE_OVERLAY.accepts(&window), "{exe}");
            }
        }

        let panda = OverlayCandidate {
            exe_name: Some("YMHAPPYPANDA.EXE"),
            ..yolomouse()
        };
        assert!(YOLOMOUSE_OVERLAY.accepts(&panda));
        for invalid in [
            OverlayCandidate { class: "YoloMouseUiShellClass", ..panda },
            OverlayCandidate { title: "Settings", ..panda },
            OverlayCandidate { click_through: false, ..panda },
            OverlayCandidate { shown: false, ..panda },
        ] {
            assert!(!YOLOMOUSE_OVERLAY.accepts(&invalid), "{invalid:?}");
        }
    }

    #[test]
    fn rejects_unknown_ym_executables_and_partial_matches() {
        for exe in [
            "YmHappyFox.exe",
            "YmOtherPanda.exe",
            "YmHappyPanda.exe.bak",
            "NotYmHappyPanda.exe",
            "YmHappyPanda",
            "YoloLauncher.exe",
        ] {
            let window = OverlayCandidate {
                exe_name: Some(exe),
                ..yolomouse()
            };
            assert!(!YOLOMOUSE_OVERLAY.accepts(&window), "{exe}");
        }
    }

    #[test]
    fn exe_name_is_case_insensitive_and_optional() {
        // An elevated YoloMouse hides its image path from a normal process.
        let unreadable = OverlayCandidate {
            exe_name: None,
            ..yolomouse()
        };
        assert!(YOLOMOUSE_OVERLAY.accepts(&unreadable));
        let shouting = OverlayCandidate {
            exe_name: Some("YOLOMOUSE.EXE"),
            ..yolomouse()
        };
        assert!(YOLOMOUSE_OVERLAY.accepts(&shouting));
    }

    #[test]
    fn rejects_lookalikes_and_hidden_or_clickable_windows() {
        let cases = [
            OverlayCandidate {
                exe_name: Some("Discord.exe"),
                ..yolomouse()
            },
            OverlayCandidate {
                class: "YoloMouseUiShellClass",
                ..yolomouse()
            },
            OverlayCandidate {
                title: "YoloMouseOverlay ",
                ..yolomouse()
            },
            OverlayCandidate {
                click_through: false,
                ..yolomouse()
            },
            OverlayCandidate {
                shown: false,
                ..yolomouse()
            },
        ];
        for case in cases {
            assert!(!YOLOMOUSE_OVERLAY.accepts(&case), "{case:?}");
        }
    }

    #[test]
    fn full_monitor_overlay_over_a_windowed_game() {
        // Measured 2026-11-30: overlay inset 2 px on a 5120×1440 monitor,
        // League windowed at 1920×1200.
        let overlay = rect(2, 2, 5118, 1438);
        let client = rect(1600, 120, 3520, 1320);
        assert_eq!(
            overlay_region(overlay, (5116, 1436), client, (1920, 1200)),
            Some(OverlayRegion {
                src_x: 1598,
                src_y: 118,
                dst_x: 0,
                dst_y: 0,
                width: 1920,
                height: 1200,
            })
        );
    }

    #[test]
    fn game_partly_outside_the_overlay_gets_only_the_overlap() {
        // Borderless game whose client spills 8 px past the inset overlay.
        let overlay = rect(2, 2, 1918, 1078);
        let client = rect(-6, -6, 1926, 1086);
        assert_eq!(
            overlay_region(overlay, (1916, 1076), client, (1932, 1092)),
            Some(OverlayRegion {
                src_x: 0,
                src_y: 0,
                dst_x: 8,
                dst_y: 8,
                width: 1916,
                height: 1076,
            })
        );
    }

    #[test]
    fn negative_virtual_desktop_origins() {
        // Overlay on a monitor left of the primary one.
        let overlay = rect(-2560, -200, 0, 1240);
        let client = rect(-2000, 0, -720, 720);
        assert_eq!(
            overlay_region(overlay, (2560, 1440), client, (1280, 720)),
            Some(OverlayRegion {
                src_x: 560,
                src_y: 200,
                dst_x: 0,
                dst_y: 0,
                width: 1280,
                height: 720,
            })
        );
    }

    #[test]
    fn overlay_on_another_monitor_maps_to_nothing() {
        let overlay = rect(1920, 0, 3840, 1080);
        let client = rect(0, 0, 1920, 1080);
        assert_eq!(
            overlay_region(overlay, (1920, 1080), client, (1920, 1080)),
            None
        );
    }

    #[test]
    fn frame_sizes_lagging_a_resize_clamp_the_region() {
        let overlay = rect(0, 0, 1920, 1080);
        let client = rect(100, 100, 900, 700);
        // The overlay frame is still from before its window grew, and the
        // game frame is still from before its client grew.
        assert_eq!(
            overlay_region(overlay, (800, 600), client, (640, 480)),
            Some(OverlayRegion {
                src_x: 100,
                src_y: 100,
                dst_x: 0,
                dst_y: 0,
                width: 640,
                height: 480,
            })
        );
        assert_eq!(overlay_region(overlay, (50, 50), client, (640, 480)), None);
    }

    #[test]
    fn resize_clamping_with_offsets_on_both_frames() {
        // Overlay starts below the client top, client starts right of the
        // overlay left, and both frames lag their rects: the overlay frame
        // limits the width, the game frame limits the height.
        let overlay = rect(0, 300, 1920, 1500);
        let client = rect(100, 100, 1100, 1000);
        assert_eq!(
            overlay_region(overlay, (650, 600), client, (600, 500)),
            Some(OverlayRegion {
                src_x: 100,
                src_y: 0,
                dst_x: 0,
                dst_y: 200,
                width: 550,
                height: 300,
            })
        );
    }

    #[test]
    fn empty_or_inverted_rects_map_to_nothing() {
        let client = rect(0, 0, 1920, 1080);
        for overlay in [rect(10, 10, 10, 500), rect(500, 500, 100, 100)] {
            assert_eq!(
                overlay_region(overlay, (1920, 1080), client, (1920, 1080)),
                None
            );
        }
        assert_eq!(
            overlay_region(rect(0, 0, 1920, 1080), (1920, 1080), client, (0, 0)),
            None
        );
    }

    #[test]
    fn transparent_overlay_leaves_the_game_pixel() {
        assert_eq!(
            blend_premultiplied([10, 20, 30, 255], [0, 0, 0, 0]),
            [10, 20, 30, 255]
        );
    }

    #[test]
    fn opaque_overlay_replaces_the_game_pixel() {
        assert_eq!(
            blend_premultiplied([10, 20, 30, 255], [200, 100, 50, 255]),
            [200, 100, 50, 255]
        );
    }

    #[test]
    fn half_alpha_glow_blends_and_rounds() {
        // src = white at α 128, premultiplied → (128,128,128,128).
        // dst·(1 − 128/255) = 100·127/255 = 49.8 → 50; 128 + 50 = 178.
        assert_eq!(
            blend_premultiplied([100, 0, 255, 255], [128, 128, 128, 128]),
            [178, 128, 255, 255]
        );
    }

    #[test]
    fn additive_glow_saturates_instead_of_wrapping() {
        // Out-of-contract input (rgb > a) must not wrap around.
        assert_eq!(
            blend_premultiplied([250, 250, 250, 255], [200, 200, 200, 100])[0],
            255
        );
    }

    #[test]
    fn attaches_when_the_overlay_appears_and_keeps_it() {
        let mut tracker = OverlayTracker::default();
        let now = Instant::now();
        assert_eq!(tracker.on_poll(None, now), OverlayAction::None);
        assert_eq!(tracker.on_poll(Some(7), now), OverlayAction::Attach(7));
        tracker.attached(7);
        assert_eq!(tracker.on_poll(Some(7), now), OverlayAction::None);
    }

    #[test]
    fn detaches_when_the_overlay_disappears() {
        let mut tracker = OverlayTracker::default();
        let now = Instant::now();
        assert_eq!(tracker.on_poll(Some(7), now), OverlayAction::Attach(7));
        tracker.attached(7);
        assert_eq!(tracker.on_poll(None, now), OverlayAction::Detach);
        assert_eq!(tracker.on_poll(None, now), OverlayAction::None);
    }

    #[test]
    fn a_recreated_overlay_window_is_reattached() {
        let mut tracker = OverlayTracker::default();
        let now = Instant::now();
        tracker.on_poll(Some(7), now);
        tracker.attached(7);
        assert_eq!(tracker.on_poll(Some(9), now), OverlayAction::Attach(9));
        tracker.attached(9);
        assert_eq!(tracker.on_poll(Some(9), now), OverlayAction::None);
    }

    #[test]
    fn a_session_that_closed_on_its_own_is_reopened_on_the_next_poll() {
        let mut tracker = OverlayTracker::default();
        let now = Instant::now();
        tracker.on_poll(Some(7), now);
        tracker.attached(7);
        tracker.detached();
        assert_eq!(tracker.on_poll(Some(7), now), OverlayAction::Attach(7));
    }

    #[test]
    fn a_failed_attach_backs_off_for_that_window_only() {
        let mut tracker = OverlayTracker::default();
        let start = Instant::now();
        assert_eq!(tracker.on_poll(Some(7), start), OverlayAction::Attach(7));
        tracker.attach_failed(7, start);
        let soon = start + Duration::from_secs(1);
        assert_eq!(tracker.on_poll(Some(7), soon), OverlayAction::None);
        // A different window is tried at once.
        assert_eq!(tracker.on_poll(Some(9), soon), OverlayAction::Attach(9));
        tracker.attach_failed(9, soon);
        let later = soon + ATTACH_RETRY;
        assert_eq!(tracker.on_poll(Some(9), later), OverlayAction::Attach(9));
    }

    #[test]
    fn a_failed_window_that_goes_away_needs_no_detach() {
        let mut tracker = OverlayTracker::default();
        let now = Instant::now();
        tracker.on_poll(Some(7), now);
        tracker.attach_failed(7, now);
        assert_eq!(tracker.on_poll(None, now), OverlayAction::None);
    }

    #[test]
    fn first_timestamp_passes_through() {
        assert_eq!(monotonic_pts(None, 1.5), 1.5);
    }

    #[test]
    fn later_timestamps_pass_through() {
        assert_eq!(monotonic_pts(Some(1.0), 1.033), 1.033);
    }

    #[test]
    fn an_earlier_or_equal_timestamp_is_lifted_past_the_last() {
        // A frame recomposed at 1.040 s, then a queued game frame from 1.033 s.
        assert_eq!(monotonic_pts(Some(1.040), 1.033), 1.040 + MIN_PTS_STEP_S);
        assert_eq!(monotonic_pts(Some(2.0), 2.0), 2.0 + MIN_PTS_STEP_S);
    }
}
