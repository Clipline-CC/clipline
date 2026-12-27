use super::{LeagueInput, Sample};

// Enter and slash protect the interval before the next thumbnail. Only a
// positively identified box can authorize visual recovery from a missed close.
#[derive(Default)]
pub(super) struct Guard {
    paused: bool,
    seen: bool,
    edge: f64,
    last_frame: Option<f64>,
    /// A box was open, and no frame has confirmed yet that it closed.
    open: bool,
    pending: std::collections::VecDeque<LeagueInput>,
}

impl Guard {
    pub fn keys(&mut self, now: &Sample, prev: Option<&Sample>, time: f64) -> bool {
        if now.escape {
            self.paused = false;
        } else if now.slash && !prev.is_some_and(|s| s.slash) {
            // A slash typed into a visible box does not start a new chat.
            if self.paused {
                return true;
            }
            self.paused = true;
        } else if now.enter && !prev.is_some_and(|s| s.enter) {
            self.paused = prev.is_none() || !self.paused;
        } else {
            return self.paused;
        }
        self.edge = time;
        self.seen = false;
        self.paused
    }

    pub fn lost_focus(&mut self, time: f64) {
        self.edge = time;
        self.seen = false;
        self.pending.clear();
    }

    pub fn frame(&mut self, at: f64, view: View, mut emit: impl FnMut(LeagueInput)) {
        if self.last_frame.is_some_and(|last| at <= last) {
            return;
        }
        self.last_frame = Some(at);
        match view {
            View::Open | View::Closing => self.open = true,
            View::Clear => self.open = false,
            View::Unknown => {}
        }
        // Keep post-submit casts private until the next frame confirms or
        // rejects the first observation of the panel disappearing.
        if view == View::Closing {
            return;
        }
        if view == View::Clear {
            // Give the game time to paint a just-opened chat box.
            while self.pending.front().is_some_and(|i| i.t_s + 0.04 <= at) {
                emit(self.pending.pop_front().unwrap());
            }
        } else {
            self.pending.clear();
        }
        if at <= self.edge {
            return;
        }
        match view {
            View::Open => {
                self.paused = true;
                self.seen = true;
            }
            View::Clear if self.seen => {
                self.paused = false;
                self.seen = false;
            }
            _ => {}
        }
    }

    pub fn input(&mut self, input: LeagueInput, mut emit: impl FnMut(LeagueInput)) {
        if self.last_frame.is_some_and(|t| input.t_s - t < 0.5) {
            self.pending.push_back(input);
        } else {
            // No usable video feed, such as on a busy PC. The keyboard guard
            // already let the waiting inputs through, so keep them too, unless
            // they still wait for proof that a box closed.
            if self.open { self.pending.clear(); }
            self.pending.drain(..).for_each(&mut emit);
            emit(input);
        }
    }
}

// The GPU probe normalizes to 432 lines. Search the whole thumbnail for the
// flat input bar and colored channel selector, regardless of chat position.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum View {
    Open,
    Closing,
    Clear,
    Unknown,
}

#[derive(Default)]
pub(super) struct Detector {
    bar: Option<(usize, usize, usize, usize)>,
    missing: bool,
}

impl Detector {
    pub(super) fn observe(&mut self, nv12: &[u8], w: usize, h: usize) -> View {
        if !(100..=1280).contains(&w)
            || !w.is_multiple_of(2)
            || h != 432
            || nv12.len() != w * h * 3 / 2
        {
            self.missing = false;
            return View::Unknown;
        }
        let (y, uv) = nv12.split_at(w * h);
        if let Some((left, right, row)) = find_bar(y, uv, w) {
            self.bar = Some((left, right, row, w));
            self.missing = false;
            return View::Open;
        }
        if let Some((left, right, row, old_width)) = self.bar {
            // A cursor can hide the selector. Require the actual panel to
            // disappear on consecutive frames before reporting it closed.
            let start = row * w + left * w / old_width;
            let end = row * w + right * w / old_width;
            if filled(&y[start..end], 2) {
                self.missing = false;
                return View::Unknown;
            }
            if !self.missing {
                self.missing = true;
                return View::Closing;
            }
            self.bar = None;
        }
        View::Clear
    }
}

fn background(y: u8) -> bool {
    (40..=51).contains(&y)
}

fn filled(line: &[u8], fifths: usize) -> bool {
    line.iter().step_by(4).filter(|&&v| background(v)).count() * 20 >= fifths * line.len()
}

fn find_bar(y: &[u8], uv: &[u8], w: usize) -> Option<(usize, usize, usize)> {
    for (row, line) in y.chunks_exact(w).enumerate().step_by(2) {
        let mut left = 0;
        for right in (0..w).step_by(4).chain(std::iter::once(w)) {
            if right < w && background(line[right]) {
                continue;
            }
            let length = right - left;
            if (100..=356).contains(&length) {
                // The flat strips above and below the text are roughly
                // twelve times as wide as the field is tall.
                let mid = (length / 24).clamp(4, 13);
                for center in [row.saturating_sub(mid - 1), row + mid - 1] {
                    if center < mid + 2 || center + mid + 2 >= 432 {
                        continue;
                    }
                    let opposite = 2 * center - row;
                    if !filled(&y[opposite * w + left..opposite * w + right], 4) {
                        continue;
                    }
                    // Exclude the minimap frame and wide dark panels. The chat bar
                    // ends just beyond the two matching bands.
                    let below = (center + mid + 3).min(431);
                    if filled(&y[below * w + left..below * w + right], 3) {
                        continue;
                    }
                    // Chat has opaque blue-gray padding on both sides of
                    // the text. Game panels can match its brightness alone.
                    let neutral = [center - (mid - 3), center + (mid - 3)]
                        .into_iter()
                        .all(|r| {
                            let count = (left..right)
                                .step_by(4)
                                .filter(|&x| {
                                    let i = r / 2 * w + x;
                                    (42..=49).contains(&y[r * w + x])
                                        && (128..=135).contains(&uv[i])
                                        && (121..=130).contains(&uv[i + 1])
                                })
                                .count();
                            count * 4 * 10 >= length * 6
                        });
                    if !neutral {
                        continue;
                    }
                    let mut colored = 0;
                    for r in center - 2..=center + 2 {
                        for x in (left + mid..left + 6 * mid).step_by(2) {
                            let i = r / 2 * w + (x & !1);
                            if y[r * w + x] > 65 && uv[i] >= 134 && uv[i + 1] <= 119 {
                                colored += 1;
                            }
                        }
                    }
                    if colored >= 6 {
                        return Some((left, right, row));
                    }
                }
            }
            left = (right + 4).min(w);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap() -> LeagueInput {
        LeagueInput {
            t_s: 1.,
            action: crate::league_combo::LeagueAction::Q,
            binding: "Q".into(),
        }
    }

    #[test]
    fn a_confirmed_box_recovers_a_missed_enter() {
        let mut gate = Guard::default();
        let idle = Sample::default();
        assert!(gate.keys(
            &Sample {
                enter: true,
                ..Default::default()
            },
            Some(&idle),
            1.
        ));
        gate.frame(1.1, View::Open, |_| unreachable!());
        gate.frame(1.2, View::Unknown, |_| unreachable!());
        assert!(gate.keys(&idle, Some(&idle), 1.21));
        gate.frame(1.3, View::Clear, |_| unreachable!());
        assert!(!gate.keys(&idle, Some(&idle), 1.31));
    }

    #[test]
    fn an_unseen_box_or_stale_frame_cannot_override_keyboard_protection() {
        let mut gate = Guard::default();
        let idle = Sample::default();
        gate.keys(
            &Sample {
                enter: true,
                ..Default::default()
            },
            Some(&idle),
            1.,
        );
        gate.frame(0.99, View::Open, |_| unreachable!());
        gate.frame(1.1, View::Clear, |_| unreachable!());
        assert!(gate.keys(&idle, Some(&idle), 1.2));
        gate.frame(1.3, View::Open, |_| unreachable!());
        gate.lost_focus(1.4);
        gate.frame(1.5, View::Clear, |_| unreachable!());
        assert!(gate.keys(&idle, None, 1.6));
    }

    #[test]
    fn missed_opening_key_does_not_save_the_first_letter() {
        let mut gate = Guard::default();
        gate.frame(0.9, View::Clear, |_| unreachable!());
        gate.input(tap(), |_| unreachable!());
        gate.frame(1.02, View::Clear, |_| unreachable!());
        gate.frame(1.15, View::Open, |_| unreachable!());
        assert!(gate.keys(&Sample::default(), None, 1.16));
        gate.frame(1.5, View::Clear, |_| unreachable!());
    }

    #[test]
    fn confirmed_gameplay_keeps_the_original_input_time() {
        let mut gate = Guard::default();
        let mut saved = Vec::new();
        gate.frame(0.9, View::Clear, |_| unreachable!());
        gate.input(tap(), |_| unreachable!());
        gate.frame(1.1, View::Clear, |input| saved.push(input));
        assert_eq!(saved, [tap()]);
    }

    const W: usize = 692;
    const H: usize = 432;

    fn scene(x: usize, y: usize, h: usize, selector: bool) -> Vec<u8> {
        let mut pixels = vec![95; W * H * 3 / 2];
        pixels[W * H..].fill(128);
        for row in y..y + h {
            let start = row * W + x;
            pixels[start..start + h * 12].fill(46);
        }
        if selector {
            for row in y + h / 3..y + h * 2 / 3 {
                for col in x + h..x + 2 * h {
                    pixels[row * W + col] = 96;
                    let uv = W * H + row / 2 * W + (col & !1);
                    pixels[uv..uv + 2].copy_from_slice(&[143, 110]);
                }
            }
        }
        pixels
    }

    #[test]
    fn holding_slash_does_not_forget_a_visible_box() {
        let mut gate = Guard::default();
        let idle = Sample::default();
        gate.frame(1., View::Open, |_| unreachable!());
        assert!(gate.keys(
            &Sample {
                slash: true,
                ..Default::default()
            },
            Some(&idle),
            1.1
        ));
        gate.frame(1.2, View::Clear, |_| unreachable!());
        assert!(!gate.keys(&idle, Some(&idle), 1.3));
    }

    #[test]
    fn late_frames_do_not_lose_a_waiting_input() {
        let mut gate = Guard::default();
        let mut saved = Vec::new();
        let next = LeagueInput { t_s: 1.6, ..tap() };
        gate.frame(0.9, View::Clear, |_| unreachable!());
        gate.input(tap(), |_| unreachable!());
        // No frame arrives in between.
        gate.input(next.clone(), |i| saved.push(i));
        assert_eq!(saved, [tap(), next]);
    }

    #[test]
    fn late_frames_do_not_confirm_a_closing_box() {
        let (_, mut gate) = submit_then_cast();
        let mut saved = Vec::new();
        let next = LeagueInput { t_s: 1.61, ..tap() };
        gate.input(next.clone(), |i| saved.push(i));
        assert_eq!(saved, [next]);
    }

    #[test]
    fn late_frames_do_not_confirm_a_box_that_was_still_open() {
        let mut gate = Guard::default();
        let mut saved = Vec::new();
        let next = LeagueInput { t_s: 1.6, ..tap() };
        gate.frame(0.9, View::Open, |_| unreachable!());
        gate.input(tap(), |_| unreachable!());
        gate.input(next.clone(), |i| saved.push(i));
        assert_eq!(saved, [next]);
    }

    #[test]
    fn an_unavailable_video_feed_keeps_keyboard_protection() {
        let mut gate = Guard::default();
        let mut saved = Vec::new();
        let idle = Sample::default();
        gate.frame(0.1, View::Clear, |_| unreachable!());
        gate.input(tap(), |i| saved.push(i));
        assert_eq!(saved, [tap()]);
        assert!(gate.keys(
            &Sample {
                enter: true,
                ..Default::default()
            },
            Some(&idle),
            1.1
        ));
        assert!(gate.keys(&idle, Some(&idle), 9.));
    }

    fn submit_then_cast() -> (Detector, Guard) {
        let mut detector = Detector::default();
        let mut gate = Guard::default();
        let open = detector.observe(&scene(23, 309, 14, true), W, H);
        gate.frame(0.9, open, |_| unreachable!());
        let enter = Sample {
            enter: true,
            ..Default::default()
        };
        assert!(!gate.keys(&enter, Some(&Sample::default()), 0.95));
        assert!(!gate.keys(&Sample::default(), Some(&enter), 0.98));
        gate.input(tap(), |_| unreachable!());
        let first = detector.observe(&vec![95; W * H * 3 / 2], W, H);
        gate.frame(1.1, first, |_| unreachable!());
        (detector, gate)
    }

    #[test]
    fn confirmed_close_keeps_the_cast_immediately_after_submit() {
        let (mut detector, mut gate) = submit_then_cast();
        let mut saved = Vec::new();
        let second = detector.observe(&vec![95; W * H * 3 / 2], W, H);
        gate.frame(1.2, second, |input| saved.push(input));
        assert_eq!(saved, [tap()]);
    }

    #[test]
    fn reappearing_or_obscured_chat_discards_the_unconfirmed_cast() {
        for selector in [true, false] {
            let (mut detector, mut gate) = submit_then_cast();
            let view = detector.observe(&scene(23, 309, 14, selector), W, H);
            gate.frame(1.2, view, |_| unreachable!());
            gate.frame(1.5, View::Clear, |_| unreachable!());
        }
    }

    #[test]
    fn resizing_after_chat_at_the_bottom_right_requires_two_clear_frames() {
        let mut detector = Detector::default();
        assert_eq!(
            detector.observe(&scene(580, 421, 9, true), W, H),
            View::Open
        );
        let narrow = vec![95; 400 * H * 3 / 2];
        assert_eq!(detector.observe(&narrow, 400, H), View::Closing);
        assert_eq!(detector.observe(&narrow, 400, H), View::Clear);
    }

    #[test]
    fn detects_scaled_and_moved_input_bars() {
        for (x, y, h) in [(23, 309, 14), (571, 16, 9), (140, 125, 24)] {
            let mut detector = Detector::default();
            assert_eq!(detector.observe(&scene(x, y, h, true), W, H), View::Open);
        }
    }

    #[test]
    fn a_dark_panel_without_a_selector_is_not_chat() {
        let mut detector = Detector::default();
        assert_eq!(
            detector.observe(&scene(23, 309, 14, false), W, H),
            View::Clear
        );
    }

    #[test]
    fn colored_icons_inside_a_tall_death_recap_panel_are_not_chat() {
        let mut pixels = scene(4, 126, 9, true);
        for row in 60..180 {
            if !(126..135).contains(&row) {
                pixels[row * W + 4..row * W + 112].fill(46);
            }
        }
        assert_eq!(Detector::default().observe(&pixels, W, H), View::Clear);
    }

    #[test]
    fn occlusion_and_bad_frames_cannot_confirm_closure() {
        let mut detector = Detector::default();
        let bar = scene(23, 309, 14, true);
        let clear = vec![95; bar.len()];
        assert_eq!(detector.observe(&bar, W, H), View::Open);
        assert_eq!(detector.observe(&clear, W, H), View::Closing);
        assert_eq!(detector.observe(&[], W, H), View::Unknown);
        assert_eq!(detector.observe(&clear, W, H), View::Closing);
        assert_eq!(
            detector.observe(&scene(23, 309, 14, false), W, H),
            View::Unknown
        );
        assert_eq!(detector.observe(&clear, W, H), View::Closing);
        assert_eq!(detector.observe(&clear, W, H), View::Clear);
    }
}
