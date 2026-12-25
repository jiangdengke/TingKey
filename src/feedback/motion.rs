//! Time-based interpolation. No AppKit, scheduling or audio capture here.
use std::f64::consts::TAU;

const ENTER: f64 = 200.;
const EXIT: f64 = 140.;
pub const DOT: f64 = 6.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Listening,
    Busy,
    Still,
    Success,
    Warning,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub width: f64,
    pub opacity: f64,
    pub label: f64,
    pub heights: [f64; 4],
    pub offsets: [f64; 4],
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            width: 0.,
            opacity: 0.,
            label: 0.,
            heights: [DOT; 4],
            offsets: [0.; 4],
        }
    }
}

#[derive(Default)]
pub struct Motion {
    start: u64,
    last: u64,
    from: Frame,
    frame: Frame,
    width: f64,
}

impl Motion {
    /// Retarget from the last *displayed* geometry, including mid-dismissal.
    pub fn transition(&mut self, now: u64, width: f64) {
        self.start = now;
        self.last = now;
        self.width = width;
        self.from = self.frame;
        if width > 0. && self.from.opacity == 0. {
            self.from.width = width - 22.;
        }
    }

    pub fn sample(
        &mut self,
        now: u64,
        mark: Mark,
        levels: [u8; 4],
        reduced: bool,
    ) -> (Frame, bool) {
        let elapsed = now.saturating_sub(self.start) as f64;
        let dt = now.saturating_sub(self.last) as f64;
        self.last = now;
        let hiding = self.width == 0.;
        let duration = if hiding { EXIT } else { ENTER };
        let t = if reduced {
            1.
        } else {
            (elapsed / duration).min(1.)
        };
        let eased = if hiding { t * t } else { 1. - (1. - t).powi(3) };
        let width = if hiding {
            (self.from.width - 8.).max(0.)
        } else {
            self.width
        };
        self.frame.width = self.from.width + (width - self.from.width) * eased;
        self.frame.opacity = if hiding {
            self.from.opacity * (1. - eased)
        } else {
            self.from.opacity + (1. - self.from.opacity) * eased
        };
        // Defer the new label until the capsule has enough room. This also
        // covers a fast restart with a much longer hands-free caption.
        self.frame.label = if hiding {
            self.from.label * (1. - eased)
        } else {
            let room = (1. - (self.width - self.frame.width) / 10.).clamp(0., 1.);
            (t * 1.6).min(room)
        };
        if !hiding {
            for (i, level) in levels.into_iter().enumerate() {
                let height = &mut self.frame.heights[i];
                let amplitude = [12., 22., 16., 10.][i];
                let target = if mark == Mark::Listening {
                    DOT + amplitude * (level as f64 / 255.)
                } else {
                    DOT
                };
                let tau = if target > *height { 42. } else { 95. };
                *height = if reduced {
                    if mark == Mark::Listening {
                        DOT + amplitude * 0.72
                    } else {
                        DOT
                    }
                } else {
                    target + (*height - target) * (-dt / tau).exp()
                };
                // A single traveling ripple reads as processing, not sound.
                let offset = if mark == Mark::Busy && !reduced {
                    ((elapsed / 960. - i as f64 * 0.105) * TAU)
                        .sin()
                        .max(0.)
                        .powi(2)
                        * 5.
                        - 1.
                } else {
                    0.
                };
                self.frame.offsets[i] = self.from.offsets[i] * (1. - eased) + offset * eased;
            }
        }
        let looping = !hiding && matches!(mark, Mark::Listening | Mark::Busy);
        (self.frame, !reduced && (t < 1. || looping))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarting_during_exit_retains_alpha_and_width() {
        let mut m = Motion::default();
        m.transition(0, 190.);
        let (full, _) = m.sample(200, Mark::Listening, [0; 4], false);
        assert_eq!((full.width, full.opacity), (190., 1.));
        m.transition(210, 0.);
        let (half, _) = m.sample(280, Mark::Listening, [0; 4], false);
        m.transition(280, 155.);
        let (again, _) = m.sample(280, Mark::Busy, [0; 4], false);
        assert_eq!((half.width, half.opacity), (again.width, again.opacity));
        assert!(again.opacity > 0. && again.opacity < 1.);
        assert_eq!(m.sample(500, Mark::Busy, [0; 4], false).0.width, 155.);
    }

    #[test]
    fn expansion_never_exposes_a_cramped_caption() {
        let mut m = Motion::default();
        m.transition(0, 115.);
        m.sample(200, Mark::Success, [0; 4], false);
        m.transition(201, 310.);
        for ms in 201..=401 {
            let (f, _) = m.sample(ms, Mark::Listening, [0; 4], false);
            assert!(f.label == 0. || f.width >= 300.);
        }
        assert_eq!(m.frame.label, 1.);
    }

    #[test]
    fn voice_uses_measured_energy_and_settles_back_to_dots() {
        let mut m = Motion::default();
        m.transition(0, 190.);
        let (silent, _) = m.sample(200, Mark::Listening, [0; 4], false);
        assert_eq!(silent.heights, [DOT; 4]);
        let (loud, _) = m.sample(300, Mark::Listening, [0, 255, 180, 0], false);
        assert_eq!(loud.heights[0], DOT);
        assert!(loud.heights[1] > loud.heights[2] && loud.heights[2] > DOT);
        m.transition(300, 140.);
        let (busy, _) = m.sample(980, Mark::Busy, [255; 4], false);
        assert!(busy.heights.iter().all(|h| *h < DOT + 0.1));
        assert!(busy.offsets.iter().any(|y| y.abs() > 0.1));
    }

    #[test]
    fn no_frame_timer_after_exit_or_under_reduced_motion() {
        let mut m = Motion::default();
        m.transition(20, 132.);
        let (still, animate) = m.sample(20, Mark::Listening, [0; 4], true);
        assert!(!animate);
        assert_eq!(still.opacity, 1.);
        assert_eq!(still, m.sample(300, Mark::Listening, [255; 4], true).0);
        m.transition(310, 118.);
        assert!(!m.sample(510, Mark::Success, [0; 4], false).1);
        m.transition(550, 0.);
        let (gone, animate) = m.sample(690, Mark::Success, [0; 4], false);
        assert_eq!(gone.opacity, 0.);
        assert!(!animate);
    }
}
