//! How many frames frame generation shows for each one drawn: the graphics settings' choice,
//! or for Auto, as many as bring the game up to the screen's refresh rate, from how long its
//! frames take to make (the player's and the editor's Play alike).

use umbara_scene::settings::FrameGeneration;

/// The most frames shown for each one drawn (4x).
pub const MAX_MULTIPLIER: u32 = 4;

/// How long Auto waits, a change wanted all along, before going up (a slower stretch) and down
/// (a faster one: slower to trust).
const UP_AFTER: f32 = 0.5;
const DOWN_AFTER: f32 = 1.5;
/// How much slower than the screen's refresh a frame may be before Auto goes up, and how much
/// faster before it goes down (in refreshes): between, it stays as it is.
const SLACK: f32 = 0.1;

/// Frame generation's choice from frame to frame: Auto's, kept steady.
#[derive(Clone, Debug)]
pub struct FrameGenChoice {
    current: u32,
    /// How long a frame takes to make (seconds), smoothed.
    work: Option<f32>,
    /// The change Auto wants and how long it's wanted it.
    wanted: Option<(u32, f32)>,
}

impl Default for FrameGenChoice {
    fn default() -> Self {
        FrameGenChoice {
            current: 1,
            work: None,
            wanted: None,
        }
    }
}

impl FrameGenChoice {
    /// The frames to show for the one just drawn (1: frame generation off), for `setting`:
    /// Auto from the screen's refresh rate (`display_hz`) and how long the frame took to make
    /// (`work_ms`: the CPU's or the GPU's, the longer; none when not known), `dt` after the
    /// last.
    pub fn multiplier(
        &mut self,
        setting: FrameGeneration,
        display_hz: f32,
        work_ms: Option<f32>,
        dt: f32,
    ) -> u32 {
        if let Some(n) = setting.multiplier() {
            // Auto, switched to, starts from the choice before.
            self.current = n;
            self.wanted = None;
            return n;
        }
        if let Some(ms) = work_ms.filter(|ms| ms.is_finite() && *ms > 0.0) {
            let s = ms / 1000.0;
            // Smoothed over a quarter of a second or so.
            let k = 1.0 - (-dt.max(0.0) / 0.25).exp();
            self.work = Some(self.work.map_or(s, |w| w + (s - w) * k));
        }
        let Some(work) = self.work else {
            return self.current;
        };
        if display_hz.is_nan() || display_hz <= 0.0 {
            return self.current;
        }
        // Refreshes a frame takes: 1.5 at 60 Hz for a game at 40 frames a second.
        let need = work * display_hz;
        let at = |n: f32| (n.ceil() as u32).clamp(1, MAX_MULTIPLIER);
        let up = at(need - SLACK);
        let down = at(need + SLACK);
        let want = if up > self.current {
            Some(up)
        } else if down < self.current {
            Some(down)
        } else {
            None
        };
        self.wanted = match (want, self.wanted) {
            (Some(w), Some((was, held))) if (w > self.current) == (was > self.current) => {
                Some((w, held + dt))
            }
            (Some(w), _) => Some((w, 0.0)),
            (None, _) => None,
        };
        if let Some((w, held)) = self.wanted {
            let after = if w > self.current {
                UP_AFTER
            } else {
                DOWN_AFTER
            };
            if held >= after {
                self.current = w;
                self.wanted = None;
            }
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Auto's choice after `secs` of frames taking `ms` at 60 a second, from `c`.
    fn run(c: &mut FrameGenChoice, ms: f32, secs: f32) -> u32 {
        let mut n = 1;
        for _ in 0..(secs * 60.0) as u32 {
            n = c.multiplier(FrameGeneration::Auto, 60.0, Some(ms), 1.0 / 60.0);
        }
        n
    }

    #[test]
    fn auto_brings_the_game_up_to_the_refresh_rate() {
        let mut c = FrameGenChoice::default();
        // At 60 Hz: 60 frames a second need none, 40 two, 25 three, 18 four.
        assert_eq!(run(&mut c, 16.0, 2.0), 1);
        assert_eq!(run(&mut c, 25.0, 2.0), 2);
        assert_eq!(run(&mut c, 40.0, 2.0), 3);
        assert_eq!(run(&mut c, 55.0, 2.0), 4);
        // Slower still: four at most.
        assert_eq!(run(&mut c, 200.0, 2.0), 4);
        // Faster again: back down.
        assert_eq!(run(&mut c, 12.0, 4.0), 1);
    }

    #[test]
    fn auto_doesnt_change_for_a_moment_or_at_the_edge() {
        let mut c = FrameGenChoice::default();
        assert_eq!(run(&mut c, 25.0, 2.0), 2);
        // A hitch of a few frames: still two.
        assert_eq!(run(&mut c, 60.0, 0.1), 2);
        assert_eq!(run(&mut c, 25.0, 1.0), 2);
        // Just under two refreshes, then just over: no flipping between two and three.
        assert_eq!(run(&mut c, 32.5, 3.0), 2);
        assert_eq!(run(&mut c, 34.5, 3.0), 2);
        // And just under one refresh from two: it stays at two until clearly faster.
        assert_eq!(run(&mut c, 16.0, 3.0), 2);
        assert_eq!(run(&mut c, 14.0, 3.0), 1);
    }

    #[test]
    fn a_fixed_choice_is_kept_and_auto_starts_from_it() {
        let mut c = FrameGenChoice::default();
        assert_eq!(c.multiplier(FrameGeneration::X3, 60.0, Some(5.0), 0.016), 3);
        assert_eq!(
            c.multiplier(FrameGeneration::Off, 60.0, Some(50.0), 0.016),
            1
        );
        assert_eq!(c.multiplier(FrameGeneration::X4, 60.0, None, 0.016), 4);
        // Auto without a time yet: as it was.
        assert_eq!(c.multiplier(FrameGeneration::Auto, 60.0, None, 0.016), 4);
    }
}
