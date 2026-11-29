// Acceleration is in g. Small changes in board inclination on the chest shift the
// gravity vector. By default the end-exhale resting position is the reference.
// An optional guided breath also supplies the axis and sign for this placement.
const AUTO_SETTLE_MS: u32 = 1_000;
const AUTO_FACE_SPAN: f32 = 0.015; // 15 mg expands the face fully without a guided breath.
const SETTLE_MS: u32 = 2_600;
const CUE_MS: u32 = 3_200;
const MIN_SPAN: f32 = 0.004;

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) enum Phase {
    #[default]
    Ready,
    AutoSettle,
    GuidedSettle,
    LearnIn,
    LearnOut,
    Still,
    Inhaling,
    Exhaling,
    Weak,
    Moved,
    Offline,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) struct Reading {
    pub phase: Phase,
    pub mg: Option<i32>,
    pub expansion: i32, // Rounded display steps from end-exhale (0) to end-inhale (32).
}

#[derive(Default)]
pub(super) struct Breathing {
    phase: Phase,
    started: u32,
    last_sample: Option<u32>,
    filtered: [f32; 3],
    rest: [f32; 3],
    axis: usize,
    signed_span: f32,
    noise: f32,
    trend: Trend,
}

#[derive(Default)]
struct Trend {
    low: i32,
    high: i32,
    last_progress: u32,
    pending: Option<(Phase, u32)>,
}

impl Trend {
    fn reset(&mut self, now: u32, mg: i32) {
        *self = Self {
            low: mg,
            high: mg,
            last_progress: now,
            pending: None,
        };
    }

    fn update(&mut self, now: u32, mg: i32, current: Phase) -> Phase {
        use Phase::{Exhaling, Inhaling, Still};
        // Measure travel from a turning point in the same milli-g shown on screen.
        // Several small increases count even if each one is separated by a pause.
        const TURN_MG: i32 = 3;
        if (current == Inhaling && mg > self.high) || (current == Exhaling && mg < self.low) {
            self.last_progress = now;
        }
        self.low = self.low.min(mg);
        self.high = self.high.max(mg);
        let next = if current != Inhaling && mg - self.low >= TURN_MG {
            Some(Inhaling)
        } else if current != Exhaling && self.high - mg >= TURN_MG {
            Some(Exhaling)
        } else {
            None
        };
        if let Some(direction) = next {
            match self.pending {
                Some((p, since)) if p == direction => {
                    if now.wrapping_sub(since) >= 120 {
                        self.reset(now, mg);
                        return direction;
                    }
                }
                _ => self.pending = Some((direction, now)),
            }
        } else {
            self.pending = None;
            if current != Still && now.wrapping_sub(self.last_progress) >= 1_400 {
                self.reset(now, mg);
                return Still;
            }
        }
        current
    }
}

fn largest(v: [f32; 3]) -> usize {
    let mut axis = 0;
    for i in 1..3 {
        if v[i].abs() > v[axis].abs() {
            axis = i;
        }
    }
    axis
}

impl Breathing {
    pub fn tap(&mut self) -> Reading {
        match self.phase {
            Phase::Ready => self.reset_to(Phase::AutoSettle),
            // Ignore a second tap while acquiring the resting position.
            Phase::AutoSettle => self.reading(None, 0),
            _ => self.reset_to(Phase::GuidedSettle),
        }
    }

    pub fn sensor_recovered(&mut self) {
        if self.phase != Phase::Ready {
            self.reset_to(Phase::AutoSettle);
        }
    }

    fn reset_to(&mut self, phase: Phase) -> Reading {
        *self = Self {
            phase,
            ..Self::default()
        };
        self.reading(None, 0)
    }

    fn reading(&self, signal: Option<f32>, expansion: i32) -> Reading {
        Reading {
            phase: self.phase,
            mg: signal.map(|g| (g * 1000.0) as i32),
            expansion,
        }
    }

    fn begin_tracking(&mut self, now: u32, signed_span: f32) -> Reading {
        self.signed_span = signed_span;
        self.rest = self.filtered;
        self.phase = Phase::Still;
        self.trend.reset(now, 0);
        self.reading(Some(0.0), 0)
    }

    pub fn sample(&mut self, now: u32, raw: [f32; 3]) -> Reading {
        use Phase::*;
        if self.phase == Ready {
            return Reading::default();
        }
        let dt = match self.last_sample.replace(now) {
            Some(last) => now.wrapping_sub(last),
            None => {
                self.filtered = raw;
                self.rest = raw;
                self.started = now;
                0
            }
        };
        let elapsed = now.wrapping_sub(self.started);
        let residual = core::array::from_fn(|i| raw[i] - self.filtered[i]);
        let jitter = residual[largest(residual)].abs();
        let alpha = dt as f32 / (140.0 + dt as f32);
        for (value, error) in self.filtered.iter_mut().zip(residual) {
            *value += alpha * error;
        }
        let delta = core::array::from_fn(|i| self.filtered[i] - self.rest[i]);
        let axis = largest(delta);
        let excursion = delta[axis].abs();
        let limit = match self.phase {
            Still | Inhaling | Exhaling if self.signed_span != 0.0 => {
                (2.5 * self.signed_span.abs()).max(0.035)
            }
            _ => 0.18,
        };
        if matches!(self.phase, LearnIn | LearnOut | Still | Inhaling | Exhaling)
            && (dt > 400 || jitter > 0.10 || excursion > limit)
        {
            if matches!(self.phase, Still | Inhaling | Exhaling) && self.signed_span == 0.0 {
                return self.reset_to(AutoSettle);
            }
            self.phase = Moved;
        }
        match self.phase {
            AutoSettle => {
                if excursion > 0.006 || jitter > 0.012 || dt > 400 {
                    self.rest = self.filtered;
                    self.started = now;
                } else if elapsed >= AUTO_SETTLE_MS {
                    return self.begin_tracking(now, 0.0);
                }
                self.reading(None, 0)
            }
            Weak | Moved => self.reading(Some(excursion), 0),
            GuidedSettle => {
                // Ignore the initial touch. Learn the noise floor only while settling.
                if elapsed > 650 {
                    if jitter > 0.025 || dt > 400 {
                        self.started = now;
                        self.noise = 0.0;
                    } else {
                        self.noise += alpha * (jitter - self.noise);
                        if elapsed >= SETTLE_MS {
                            self.rest = self.filtered;
                            self.phase = LearnIn;
                            self.started = now;
                        }
                    }
                }
                self.reading(None, 0)
            }
            LearnIn => {
                if elapsed >= CUE_MS {
                    self.axis = axis;
                    self.signed_span = delta[axis];
                    self.phase = if excursion >= MIN_SPAN.max(6.0 * self.noise) {
                        LearnOut
                    } else {
                        Weak
                    };
                    self.started = now;
                }
                self.reading(
                    Some(excursion),
                    if self.phase == Weak {
                        0
                    } else {
                        (elapsed.min(CUE_MS) * 32 / CUE_MS) as i32
                    },
                )
            }
            LearnOut => {
                let expansion = 32 - (elapsed.min(CUE_MS) * 32 / CUE_MS) as i32;
                if elapsed >= CUE_MS {
                    // A one-way posture change cannot establish the direction of a breath.
                    if excursion > 0.50 * self.signed_span.abs() {
                        self.phase = Weak;
                    } else {
                        return self.begin_tracking(now, self.signed_span - delta[self.axis]);
                    }
                }
                self.reading(Some(excursion), expansion)
            }
            Still | Inhaling | Exhaling => {
                let (signal, span) = if self.signed_span == 0.0 {
                    (excursion, AUTO_FACE_SPAN)
                } else {
                    (
                        delta[self.axis] * self.signed_span.signum(),
                        self.signed_span.abs(),
                    )
                };
                let mg = (signal * 1000.0) as i32;
                self.phase = self.trend.update(now, mg, self.phase);
                Reading {
                    phase: self.phase,
                    mg: Some(mg),
                    expansion: (32.0 * (signal / span).clamp(0.0, 1.0)) as i32,
                }
            }
            Ready | Offline => self.reading(None, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Trace {
        detector: Breathing,
        now: u32,
        axis: usize,
    }

    impl Trace {
        fn new(axis: usize) -> Self {
            let mut detector = Breathing::default();
            detector.reset_to(Phase::GuidedSettle);
            Self {
                detector,
                now: u32::MAX - 4000,
                axis,
            }
        }

        fn feed(&mut self, tilt: f32) -> Reading {
            let mut sample = [0.0; 3];
            sample[self.axis] = tilt;
            sample[(self.axis + 1) % 3] = (1.0 - tilt * tilt).sqrt();
            let reading = self.detector.sample(self.now, sample);
            self.now = self.now.wrapping_add(40);
            reading
        }

        fn ramp(&mut self, from: f32, to: f32, count: usize) -> Reading {
            let mut last = Reading::default();
            for i in 1..=count {
                last = self.feed(from + (to - from) * i as f32 / count as f32);
            }
            last
        }

        fn calibrate(&mut self, span: f32) {
            assert_eq!(self.ramp(0.0, 0.0, 66).phase, Phase::LearnIn);
            assert_eq!(self.ramp(0.0, span, 80).phase, Phase::LearnOut);
            assert_eq!(self.ramp(span, 0.0, 80).phase, Phase::Still);
        }
    }

    #[test]
    fn tracks_measured_phase_and_expansion_in_either_direction_on_every_axis() {
        for axis in 0..3 {
            for span in [-0.038, 0.018] {
                let mut trace = Trace::new(axis);
                trace.calibrate(span);
                let rising = trace.ramp(0.0, span, 54);
                assert_eq!(rising.phase, Phase::Inhaling);
                assert!(rising.expansion >= 26 && rising.mg.unwrap() > 10);
                let hold = trace.ramp(span, span, 64);
                assert_eq!(hold.phase, Phase::Still);
                assert!(hold.expansion >= 26);
                let falling = trace.ramp(span, 0.0, 72);
                assert_eq!(falling.phase, Phase::Exhaling);
                assert!(falling.expansion < 6);
                assert_eq!(trace.ramp(0.0, 0.0, 60).phase, Phase::Still);
            }
        }
    }

    #[test]
    fn waits_for_a_tap_then_tracks_small_rises_and_falls_in_displayed_mg() {
        let mut trace = Trace {
            detector: Breathing::default(),
            now: u32::MAX - 1600,
            axis: 2,
        };
        assert_eq!(trace.ramp(0.0, 0.0, 80), Reading::default());
        assert_eq!(trace.ramp(0.0, 0.05, 50), Reading::default());
        trace.detector.sensor_recovered();
        assert_eq!(trace.feed(0.0), Reading::default());
        assert_eq!(trace.detector.tap().phase, Phase::AutoSettle);
        assert_eq!(trace.detector.tap().phase, Phase::AutoSettle);
        assert_eq!(trace.feed(0.0).phase, Phase::AutoSettle);
        assert_eq!(trace.ramp(0.0, 0.0, 26).phase, Phase::Still);
        let inhale = trace.ramp(0.0, -0.010, 130);
        assert!(matches!(inhale.mg, Some(9..=10)));
        assert_eq!(inhale.phase, Phase::Inhaling);
        assert!(inhale.expansion > 15);
        trace.ramp(-0.010, -0.016, 50);
        assert_eq!(trace.ramp(-0.016, -0.016, 55).phase, Phase::Still);
        let exhale = trace.ramp(-0.016, -0.010, 70);
        assert_eq!(exhale.mg, Some(10));
        assert_eq!(exhale.phase, Phase::Exhaling);
        assert!(exhale.expansion < 30);
        assert_eq!(trace.ramp(-0.010, 0.0, 100).phase, Phase::Exhaling);
        assert_eq!(trace.ramp(0.0, 0.0, 60).phase, Phase::Still);
    }

    #[test]
    fn deep_calibration_still_detects_a_slow_ten_mg_breath_and_ignores_jitter() {
        let mut trace = Trace::new(0);
        trace.calibrate(0.080);
        trace.ramp(0.0, 0.0, 60);
        for i in 0..80 {
            assert_eq!(
                trace.feed(if i % 2 == 0 { -0.001 } else { 0.001 }).phase,
                Phase::Still
            );
        }
        assert_eq!(trace.ramp(0.0, 0.010, 150).phase, Phase::Inhaling);
        assert_eq!(trace.ramp(0.010, 0.0, 150).phase, Phase::Exhaling);
    }

    #[test]
    fn automatic_tracking_settles_again_after_placement_changes() {
        let mut trace = Trace {
            detector: Breathing::default(),
            now: 0,
            axis: 1,
        };
        trace.detector.tap();
        trace.ramp(0.0, 0.0, 30);
        assert_eq!(trace.feed(0.3).phase, Phase::AutoSettle);
        assert_eq!(trace.ramp(0.3, 0.3, 30).mg, Some(0));
        assert_eq!(trace.ramp(0.3, 0.31, 80).phase, Phase::Inhaling);
    }

    #[test]
    fn rejects_noise_and_posture_change_during_calibration() {
        let mut trace = Trace::new(1);
        trace.ramp(0.0, 0.0, 66);
        for i in 0..80 {
            trace.feed(if i % 2 == 0 { 0.001 } else { -0.001 });
        }
        assert_eq!(trace.feed(0.0).phase, Phase::Weak);
        trace.detector.tap();
        trace.ramp(0.0, 0.0, 66);
        trace.ramp(0.0, 0.035, 80);
        assert_eq!(trace.ramp(0.035, 0.035, 80).phase, Phase::Weak);
    }

    #[test]
    fn rejects_jostling_and_gaps_and_allows_recalibration() {
        let mut trace = Trace::new(2);
        trace.calibrate(0.025);
        assert_eq!(trace.feed(0.45).phase, Phase::Moved);
        trace.detector.tap();
        trace.calibrate(-0.03);
        trace.now = trace.now.wrapping_add(850);
        assert_eq!(trace.feed(0.0).phase, Phase::Moved);
    }
}
