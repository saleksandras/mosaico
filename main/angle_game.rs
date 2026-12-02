const HOLD_MS: u32 = 1_000;
pub(super) const TARGETS: [i16; 3] = [40, -25, 15];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Reading {
    Offline,
    Upright,
    Aiming(i16),
    Holding(i16, u8), // tenths of a second held
    Matched,
}

#[derive(Default)]
pub(super) struct AngleGame {
    pub round: usize,
    filtered: Option<(u32, f32)>,
    hold_start: Option<u32>,
    matched_at: Option<u32>,
}

impl AngleGame {
    pub fn finished(&self) -> bool {
        self.round + 1 == TARGETS.len() && self.matched_at.is_some()
    }

    fn pause(&mut self) {
        self.filtered = None;
        self.hold_start = None;
    }

    pub fn resume(&mut self, available: bool) -> Reading {
        self.pause();
        if self.matched_at.is_some() {
            Reading::Matched
        } else if available {
            Reading::Upright
        } else {
            Reading::Offline
        }
    }

    pub fn sample(&mut self, now: u32, sample: Option<[f32; 3]>) -> Reading {
        if let Some(at) = self.matched_at {
            if self.finished() || now.wrapping_sub(at) < 800 {
                return Reading::Matched;
            }
            self.round += 1;
            self.matched_at = None;
            self.pause();
        }
        let Some([x, y, z]) = sample else {
            self.pause();
            return Reading::Offline;
        };
        // Roll is measured in the plane of the display. Near face-up or in free fall
        // there is too little gravity in that plane for a meaningful angle.
        let planar = x * x + y * y;
        if planar < 0.5 * 0.5 || !(0.8 * 0.8..=1.2 * 1.2).contains(&(planar + z * z)) {
            self.pause();
            return Reading::Upright;
        }
        // As on the face, lowering the right edge produces negative X acceleration.
        let roll = libm::atan2f(-x, y.abs()).to_degrees();
        let filtered = match self.filtered {
            Some((last, previous)) if now.wrapping_sub(last) <= 200 => {
                previous + 0.3 * (roll - previous)
            }
            _ => {
                self.hold_start = None;
                roll
            }
        };
        self.filtered = Some((now, filtered));
        let degrees = libm::roundf(filtered) as i16;
        let target = f32::from(TARGETS[self.round]);
        if (filtered - target).abs() > 2.0 || (roll - target).abs() > 3.0 {
            self.hold_start = None;
            return Reading::Aiming(degrees);
        }
        let elapsed = now.wrapping_sub(*self.hold_start.get_or_insert(now));
        if elapsed < HOLD_MS {
            return Reading::Holding(degrees, (elapsed / 100) as u8);
        }
        self.matched_at = Some(now);
        Reading::Matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tilt(degrees: i16) -> Option<[f32; 3]> {
        let radians = f32::from(degrees).to_radians();
        Some([-radians.sin(), radians.cos(), 0.0])
    }

    #[test]
    fn only_a_continuous_hold_can_finish_a_round() {
        let mut game = AngleGame::default();
        for interrupted in [None, Some([0.0, 0.0, 1.0]), tilt(-40)] {
            game.pause();
            for now in (0..=800).step_by(40) {
                game.sample(now, tilt(40));
            }
            assert!(!matches!(
                game.sample(840, interrupted),
                Reading::Holding(..)
            ));
            assert_ne!(game.sample(1040, tilt(40)), Reading::Matched);
        }
        // A stopped sampling task cannot finish a hold while the game is hidden.
        assert_eq!(game.sample(2000, tilt(40)), Reading::Holding(40, 0));
    }

    #[test]
    fn completes_three_signed_targets_across_a_clock_wrap() {
        let mut game = AngleGame::default();
        let mut now = u32::MAX - 300;
        for (round, target) in TARGETS.into_iter().enumerate() {
            for step in 0..25 {
                assert_eq!(
                    game.sample(now, tilt(target)),
                    Reading::Holding(target, (step * 40 / 100) as u8)
                );
                assert_eq!(game.round, round);
                now = now.wrapping_add(40);
            }
            assert_eq!(game.sample(now, tilt(target)), Reading::Matched);
            assert_eq!(game.finished(), round == 2);
            assert_eq!(game.sample(now.wrapping_add(400), None), Reading::Matched);
            now = now.wrapping_add(800);
        }
        assert_eq!(game.sample(now, tilt(0)), Reading::Matched);
    }
}
