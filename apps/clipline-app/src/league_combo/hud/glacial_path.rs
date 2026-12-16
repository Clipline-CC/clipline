use super::{Detector, Layout, Rule, FPS};

impl Detector<'_> {
    pub(super) fn claw_edge(
        &mut self,
        i: usize,
        frame: usize,
        time: f64,
        layout: Layout,
        rgb: &[u8],
        score: u8,
    ) -> bool {
        // Glacial Path shows white digits over muted blue-gray artwork during
        // the brief recast lockout. The ready claw is much more saturated.
        let ([r, g, b], white, area) = layout.icon_color(rgb, i);
        let timer = white * 15 >= area
            && (50..=85).contains(&r)
            && (80..=120).contains(&b)
            && g > r + 5
            && b > g + 10
            && b - r < 50;
        let ready = b > 115 && b > r + 75 && b > g + 40;
        let spell = &mut self.t.spells[i];
        let launch = spell.windup.edge(i, if timer { 100 } else { 0 });
        // Some launches skip the timer. Only accept a direct transition from
        // the ready icon to full cooldown. Intermediate frames break the run.
        let direct = spell.confirm.edge(i, if ready { 0 } else { score.max(36) });
        let cooldown = self.t.signals[i].edge(i, if score >= 36 { 100 } else { 0 });
        let recent_press = |seconds| self.latest[i].is_some_and(|p| time - p.t_s <= seconds);
        if self.opened[i].is_some_and(|s| frame - s > 2 * FPS) {
            self.opened[i] = None;
        }
        if cooldown {
            if let Some(start) = self.opened[i].take() {
                // Exclude launch spam and the automatic cooldown at expiry.
                let elapsed = frame - start;
                return (FPS * 3 / 10..FPS * 5 / 3).contains(&elapsed) && recent_press(0.25);
            }
            return direct && recent_press(0.25);
        }
        if launch && self.opened[i].is_none() && recent_press(Rule::GlacialPath.lookback(i)) {
            self.opened[i] = Some(frame);
            return true;
        }
        false
    }
}
