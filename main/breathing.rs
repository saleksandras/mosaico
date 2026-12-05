// The accelerometer measures chest inclination relative to gravity. Calibration
// gives the three-dimensional change a sign for this particular placement.
const SETTLE_MS: u32 = 2_600;
const CUE_MS: u32 = 3_200;
pub(super) const BREATHS: u8 = 3;
const MIN_DIRECTION_COSINE: f32 = 0.70;
type Vector = [f32; 3];

fn difference(a: Vector, b: Vector) -> Vector {
    core::array::from_fn(|i| a[i] - b[i])
}

fn dot(a: Vector, b: Vector) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn length(v: Vector) -> f32 {
    libm::sqrtf(dot(v, v))
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) enum Phase {
    #[default]
    Ready,
    Settle,
    LearnIn(u8),
    LearnOut(u8),
    Still,
    Inhaling,
    Exhaling,
    Weak(CalibrationIssue),
    Moved,
    Offline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CalibrationIssue {
    TooSmall,
    IncompleteReturn,
    DirectionChanged,
}

impl Phase {
    pub fn tracking(self) -> bool {
        matches!(self, Self::Inhaling | Self::Exhaling | Self::Still)
    }
}

// Keep the phase names in recorded CSVs stable as calibration feedback evolves.
impl core::fmt::Display for Phase {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Weak(_) => out.write_str("Weak"),
            phase => write!(out, "{phase:?}"),
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) struct Reading {
    pub phase: Phase,
    pub mg: Option<i32>,
    pub expansion: i32,
}

#[derive(Default)]
pub(super) struct Breathing {
    phase: Phase,
    started: u32,
    last_sample: Option<u32>,
    filtered: Vector,
    rest: Vector,
    peak: Vector, // Furthest excursion observed during this inhale cue.
    breaths: [Vector; BREATHS as usize],
    direction: Vector,
    span: f32,
    noise: f32,
    turn: f32,
    trend: Trend,
}

#[derive(Clone, Copy, Default)]
struct Position {
    signal: f32,
    delta: Vector,
}

impl Position {
    fn rises_from(self, lower: Self, threshold: f32) -> bool {
        let rise = self.signal - lower.signal;
        // A chair shift can have a small projection in the breathing direction.
        // Confirm that the movement since this turning point also points that way.
        rise >= threshold
            && rise >= MIN_DIRECTION_COSINE * length(difference(self.delta, lower.delta))
    }
}

#[derive(Default)]
struct Trend {
    low: Position,
    high: Position,
    progress: f32,
    last_progress: u32,
    pending: Option<(Phase, u32)>,
}

impl Trend {
    fn reset(&mut self, now: u32, sample: Position) {
        *self = Self {
            low: sample,
            high: sample,
            progress: sample.signal,
            last_progress: now,
            pending: None,
        };
    }

    fn update(&mut self, now: u32, sample: Position, current: Phase, turn: f32) -> Phase {
        use Phase::{Exhaling, Inhaling, Still};
        if sample.signal < self.low.signal {
            self.low = sample;
        }
        if sample.signal > self.high.signal {
            self.high = sample;
        }
        let advance = match current {
            Inhaling => self.high.signal - self.progress,
            Exhaling => self.progress - self.low.signal,
            _ => 0.0,
        };
        // Require measurable progress so small fluctuations during a pause
        // cannot keep the previous phase alive indefinitely.
        if advance >= turn * 0.25 {
            self.last_progress = now;
            self.progress = if current == Inhaling {
                self.high.signal
            } else {
                self.low.signal
            };
        }
        let next = if current != Inhaling && sample.rises_from(self.low, turn) {
            Some(Inhaling)
        } else if current != Exhaling && self.high.rises_from(sample, turn) {
            Some(Exhaling)
        } else {
            None
        };
        match (next, self.pending) {
            (Some(p), Some((old, since))) if p == old => {
                if now.wrapping_sub(since) >= 160 {
                    self.reset(now, sample);
                    return p;
                }
            }
            (Some(p), _) => self.pending = Some((p, now)),
            (None, _) => {
                self.pending = None;
                if current != Still && now.wrapping_sub(self.last_progress) >= 1_400 {
                    self.reset(now, sample);
                    return Still;
                }
            }
        }
        current
    }
}

impl Breathing {
    pub fn tap(&mut self) -> Reading {
        if self.phase != Phase::Settle {
            *self = Self {
                phase: Phase::Settle,
                ..Self::default()
            };
        }
        self.reading(None, 0)
    }

    pub fn sensor_recovered(&mut self) {
        if self.phase != Phase::Ready {
            *self = Self {
                phase: Phase::Settle,
                ..Self::default()
            };
        }
    }

    fn reading(&self, signal: Option<f32>, expansion: i32) -> Reading {
        Reading {
            phase: self.phase,
            mg: signal.map(|g| libm::roundf(g * 1000.0) as i32),
            expansion,
        }
    }

    fn finish_breath(&mut self, number: u8, end: Vector, now: u32) -> Phase {
        use Phase::*;
        let amplitude = length(self.peak);
        if amplitude < (5.0 * self.noise).max(0.0025) {
            return Weak(CalibrationIssue::TooSmall);
        }
        // The user can begin the first inhale partway through a natural
        // breath. Its exhale may pass that initial position along the same axis.
        let returned = difference(self.peak, end);
        let return_projection = dot(returned, self.peak) / amplitude;
        let breath = if number == 1 {
            if return_projection < 0.45 * amplitude
                || return_projection < MIN_DIRECTION_COSINE * length(returned)
            {
                return Weak(CalibrationIssue::IncompleteReturn);
            }
            returned
        } else {
            if length(end) > amplitude * 0.55 {
                return Weak(CalibrationIssue::IncompleteReturn);
            }
            core::array::from_fn(|i| self.peak[i] - end[i] * 0.5)
        };
        let size = length(breath);
        let index = usize::from(number - 1);
        for &earlier in &self.breaths[..index] {
            if dot(breath, earlier) < MIN_DIRECTION_COSINE * size * length(earlier) {
                return Weak(CalibrationIssue::DirectionChanged);
            }
        }
        self.breaths[index] = breath;
        self.rest = self.filtered;
        self.peak = [0.0; 3];
        self.started = now;
        if number < BREATHS {
            return LearnIn(number + 1);
        }
        // Give each breath an equal vote for orientation and use the median
        // span so one deep breath cannot dominate the turn threshold.
        let mut spans = self.breaths.map(length);
        let sum =
            core::array::from_fn(|i| self.breaths.iter().zip(spans).map(|(v, s)| v[i] / s).sum());
        let norm = length(sum);
        self.direction = sum.map(|x| x / norm);
        spans.sort_unstable_by(f32::total_cmp);
        self.span = spans[1];
        self.turn = (self.span * 0.10)
            .clamp(0.0007, 0.003)
            .max(1.5 * self.noise);
        self.trend.reset(now, Position::default());
        Still
    }

    pub fn sample(&mut self, now: u32, raw: Vector) -> Reading {
        use Phase::*;
        if matches!(self.phase, Ready | Weak(_) | Moved | Offline) {
            return self.reading(None, 0);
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
        let residual = difference(raw, self.filtered);
        let jitter = length(residual);
        let alpha = dt as f32 / (140.0 + dt as f32);
        for (value, error) in self.filtered.iter_mut().zip(residual) {
            *value += alpha * error;
        }
        let delta = difference(self.filtered, self.rest);
        if self.phase != Settle && (dt > 400 || jitter > 0.10 || length(delta) > 0.18) {
            self.phase = Moved;
            return self.reading(None, 0);
        }
        match self.phase {
            Settle => {
                // Let the disturbance from tapping the screen settle.
                if elapsed >= 900 {
                    if jitter > 0.025 || dt > 400 {
                        self.noise = 0.0;
                        self.started = now;
                    } else {
                        self.noise += (dt as f32 / (400.0 + dt as f32)) * (jitter - self.noise);
                        if elapsed >= SETTLE_MS {
                            self.rest = self.filtered;
                            self.phase = LearnIn(1);
                            self.started = now;
                        }
                    }
                }
                self.reading(None, 0)
            }
            LearnIn(n) => {
                if dot(delta, delta) > dot(self.peak, self.peak) {
                    self.peak = delta;
                }
                if elapsed >= CUE_MS {
                    self.phase = LearnOut(n);
                    self.started = now;
                }
                self.reading(None, (elapsed.min(CUE_MS) * 32 / CUE_MS) as i32)
            }
            LearnOut(n) => {
                if elapsed >= CUE_MS {
                    self.phase = self.finish_breath(n, delta, now);
                }
                self.reading(
                    (self.phase == Still).then_some(0.0),
                    32 - (elapsed.min(CUE_MS) * 32 / CUE_MS) as i32,
                )
            }
            Still | Inhaling | Exhaling => {
                let signal = dot(delta, self.direction);
                let sideways = core::array::from_fn(|i| delta[i] - signal * self.direction[i]);
                if signal.abs() > (2.5 * self.span).max(0.035)
                    || length(sideways) > (0.75 * self.span).max(0.012)
                {
                    self.phase = Moved;
                    return self.reading(None, 0);
                }
                self.phase =
                    self.trend
                        .update(now, Position { signal, delta }, self.phase, self.turn);
                self.reading(
                    Some(signal),
                    (32.0 * (signal / self.span).clamp(0.0, 1.0)) as i32,
                )
            }
            Ready | Weak(_) | Moved | Offline => self.reading(None, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const STEP: u32 = 40;

    struct Trace {
        detector: Breathing,
        now: u32,
        axis: Vector,
        noise: f32,
    }

    impl Trace {
        fn new(axis: Vector) -> Self {
            Self {
                detector: Breathing::default(),
                now: u32::MAX - 4200,
                axis,
                noise: 0.0,
            }
        }

        fn feed(&mut self, value: f32) -> Reading {
            let noise = if self.now / STEP % 2 == 0 {
                self.noise
            } else {
                -self.noise
            };
            let mut raw = self.axis.map(|v| v * value);
            raw[0] += noise;
            raw[2] += 1.0;
            let reading = self.detector.sample(self.now, raw);
            self.now = self.now.wrapping_add(STEP);
            reading
        }

        fn ramp(&mut self, from: f32, to: f32, n: u32) -> Reading {
            let mut r = Reading::default();
            for i in 1..=n {
                r = self.feed(from + (to - from) * i as f32 / n as f32);
            }
            r
        }

        fn settle(&mut self) {
            assert_eq!(self.detector.tap().phase, Phase::Settle);
            assert_eq!(self.detector.tap().phase, Phase::Settle);
            assert_eq!(self.ramp(0.0, 0.0, 66).phase, Phase::LearnIn(1));
        }

        fn breath(&mut self, span: f32, n: u8) -> Phase {
            assert_eq!(self.ramp(0.0, span, 80).phase, Phase::LearnOut(n));
            self.ramp(span, 0.0, 80).phase
        }

        fn calibrate(&mut self, span: f32) {
            self.settle();
            assert_eq!(self.breath(span, 1), Phase::LearnIn(2));
            assert_eq!(self.breath(span, 2), Phase::LearnIn(3));
            assert_eq!(self.breath(span, 3), Phase::Still);
        }
    }

    #[test]
    fn tap_guides_three_breaths_then_tracks_signed_motion_at_any_orientation() {
        for axis in [[1., 0., 0.], [0., -1., 0.], [0., 0., 1.], [-0.6, 0.8, 0.]] {
            let mut t = Trace::new(axis);
            t.detector.sensor_recovered();
            assert_eq!(t.feed(0.02), Reading::default());
            t.calibrate(0.010);
            let r = t.ramp(0., 0.010, 90);
            assert_eq!(r.phase, Phase::Inhaling);
            assert!(matches!(r.mg, Some(9..=10)) && r.expansion >= 28);
            assert_eq!(t.ramp(0.010, 0.010, 64).phase, Phase::Still);
            assert_eq!(t.ramp(0.010, -0.003, 100).phase, Phase::Exhaling);
            assert!(t.feed(-0.003).mg.unwrap() < 0);
        }
    }

    #[test]
    fn tiny_turns_do_not_wait_for_three_mg_or_a_rounded_display_step() {
        let mut t = Trace::new([-0.6, 0.8, 0.0]);
        t.calibrate(0.009);
        t.ramp(0., 0., 50);
        assert_eq!(t.ramp(0., 0.002, 25).phase, Phase::Inhaling);
        assert_eq!(t.ramp(0.002, 0., 25).phase, Phase::Exhaling);
    }

    #[test]
    fn noise_and_typical_breath_size_set_the_threshold() {
        let mut quiet = Trace::new([1., 0., 0.]);
        quiet.calibrate(0.010);
        let mut noisy = Trace::new([1., 0., 0.]);
        noisy.noise = 0.002;
        noisy.calibrate(0.020);
        assert!(noisy.detector.turn > 2.0 * quiet.detector.turn);
        for _ in 0..100 {
            assert_eq!(noisy.feed(0.).phase, Phase::Still);
        }
        let mut deep = Trace::new([1., 0., 0.]);
        deep.calibrate(0.080);
        assert!(deep.detector.turn > quiet.detector.turn);
        assert_eq!(deep.ramp(0., 0.010, 150).phase, Phase::Inhaling);
        assert_eq!(deep.ramp(0.010, 0., 150).phase, Phase::Exhaling);
    }

    #[test]
    fn rejects_weak_unreturned_and_inconsistent_calibration_breaths() {
        let mut t = Trace::new([1., 0., 0.]);
        t.settle();
        assert_eq!(t.breath(0.001, 1), Phase::Weak(CalibrationIssue::TooSmall));
        t.settle();
        t.ramp(0., 0.020, 80);
        assert_eq!(
            t.ramp(0.020, 0.020, 80).phase,
            Phase::Weak(CalibrationIssue::IncompleteReturn)
        );
        t.settle();
        assert_eq!(t.breath(0.020, 1), Phase::LearnIn(2));
        t.axis = [0., 1., 0.];
        assert_eq!(
            t.breath(0.020, 2),
            Phase::Weak(CalibrationIssue::DirectionChanged)
        );
    }

    #[test]
    fn first_inhale_can_start_partway_above_the_eventual_exhale_baseline() {
        let mut t = Trace::new([0., -1., 0.]);
        t.settle();
        assert_eq!(t.ramp(0., 0.006, 80).phase, Phase::LearnOut(1));
        assert_eq!(t.ramp(0.006, -0.010, 80).phase, Phase::LearnIn(2));
        for n in 2..=3 {
            assert_eq!(t.ramp(-0.010, 0.006, 80).phase, Phase::LearnOut(n));
            let next = if n == 3 {
                Phase::Still
            } else {
                Phase::LearnIn(n + 1)
            };
            assert_eq!(t.ramp(0.006, -0.010, 80).phase, next);
        }
        assert_eq!(t.ramp(-0.010, 0.006, 80).phase, Phase::Inhaling);
        assert_eq!(t.ramp(0.006, -0.010, 80).phase, Phase::Exhaling);
    }

    #[test]
    fn sideways_shift_jolt_sample_gap_and_recovery_require_new_calibration() {
        let mut t = Trace::new([1., 0., 0.]);
        t.calibrate(0.012);
        t.axis = [0., 1., 0.];
        assert_eq!(t.ramp(0., 0.025, 50).phase, Phase::Moved);
        t.calibrate(0.020);
        assert_eq!(t.feed(0.4).phase, Phase::Moved);
        t.calibrate(0.020);
        t.now = t.now.wrapping_add(850);
        assert_eq!(t.feed(0.).phase, Phase::Moved);
        t.detector.sensor_recovered();
        assert_eq!(t.feed(0.).phase, Phase::Settle);
    }
}
