//! Streaming selection of 20 ms frames in the existing Realtime recording.
//! Return only newly confirmed ranges. Silence beyond the tail stays local
//! unless another word follows, in which case we include the entire pause.
use super::realtime::RATE;
use core::ops::Range;

const WINDOW: usize = 7;
const PRE_ROLL: usize = 6; // 120 ms for initial consonants
const TAIL: usize = 10; // 200 ms for quiet word endings

#[derive(Default)]
pub(super) struct Detector {
    levels: [i32; WINDOW],
    frames: usize,
    sent: Option<usize>,
    until: usize,
    noise: i32,
}

impl Detector {
    pub fn push(&mut self, pcm: &[i16; RATE / 50]) -> Range<usize> {
        let index = self.frames;
        self.frames += 1;
        let (level, voiced) = features(pcm);
        let candidate = voiced && level >= 24.max(self.noise * 2);
        // Follow ambient noise slowly without learning vowels as background.
        if !voiced {
            self.noise += (level.min(4 * self.noise + 100) - self.noise) / 16;
        }
        self.levels[index % WINDOW] = if candidate { level } else { 0 };

        if candidate && self.frames >= WINDOW {
            let mut count = 0;
            let mut first = index;
            let mut low = i32::MAX;
            let mut high = 0;
            for i in self.frames - WINDOW..self.frames {
                let v = self.levels[i % WINDOW];
                if v > 0 {
                    first = first.min(i);
                    count += 1;
                    low = low.min(v);
                    high = high.max(v);
                }
            }
            // Require 80 ms of voiced sound with some modulation to reject
            // clicks and steady tones. Once started, allow sustained vowels.
            if (self.sent.is_some() && index < self.until && count >= 2)
                || (count >= 4 && high * 10 >= low * 12)
            {
                self.sent.get_or_insert(first.saturating_sub(PRE_ROLL));
                self.until = self.frames + TAIL;
            }
        }
        let Some(start) = self.sent else { return 0..0 };
        let end = self.frames.min(self.until);
        self.sent = Some(end);
        start..end
    }
}

// Average down to 8 kHz for analysis only. Remove DC and low rumble, then
// look for a repeating waveform at speech pitch (roughly 80–400 Hz).
// The original 24 kHz samples are always used for upload.
fn features(pcm: &[i16; RATE / 50]) -> (i32, bool) {
    let mut signal = [0i32; 160];
    let mut baseline = i32::from(pcm[0]);
    let mut magnitude = 0;
    let mut crossings = 0;
    let mut prev = 0;
    for (out, chunk) in signal.iter_mut().zip(pcm.chunks_exact(3)) {
        let sample = chunk.iter().map(|&s| i32::from(s)).sum::<i32>() / 3;
        baseline += (sample - baseline) / 10;
        *out = sample - baseline;
        magnitude += out.abs();
        crossings += usize::from((*out < 0) != (prev < 0));
        prev = *out;
    }
    let level = magnitude / 160;
    if level < 24 || !(3..=60).contains(&crossings) {
        return (level, false);
    }
    // Normalized absolute difference avoids floating point and squared
    // energy overflow. Compare at least 60 samples even at the lowest pitch.
    for lag in 20..=100 {
        let mut diff = 0;
        let mut total = 0;
        for (&a, &b) in signal.iter().zip(&signal[lag..]) {
            diff += (a - b).abs();
            total += a.abs() + b.abs();
        }
        if diff * 10 < total * 4 {
            return (level, true);
        }
    }
    (level, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const SILENCE: [i16; 480] = [0; 480];

    fn vowel(index: usize, hz: f32, volume: f32) -> [i16; 480] {
        core::array::from_fn(|i| {
            let phase = (index * 480 + i) as f32 * hz * core::f32::consts::TAU / RATE as f32;
            (volume * (phase.sin() + 0.4 * (3.0 * phase).sin())) as i16
        })
    }

    fn word(d: &mut Detector, hz: f32, volume: f32) -> Vec<usize> {
        (0..12)
            .flat_map(|i| d.push(&vowel(i, hz, volume * (1.0 + i as f32 / 10.0))))
            .collect()
    }

    #[test]
    fn trims_edges_and_replays_a_long_pause_exactly_once() {
        let mut d = Detector::default();
        for _ in 0..50 {
            assert!(d.push(&SILENCE).is_empty());
        }
        let mut sent = word(&mut d, 140.0, 900.0);
        assert_eq!(sent, (50 - PRE_ROLL..62).collect::<Vec<_>>());
        for _ in 0..100 {
            sent.extend(d.push(&SILENCE));
        }
        assert_eq!(sent.last(), Some(&(61 + TAIL)));
        sent.extend(word(&mut d, 220.0, 250.0));
        for _ in 0..60 {
            sent.extend(d.push(&SILENCE));
        }
        assert_eq!(sent, (50 - PRE_ROLL..174 + TAIL).collect::<Vec<_>>());
    }

    #[test]
    fn keeps_immediate_quiet_speech_but_ignores_short_presses() {
        for hz in [90.0, 170.0, 310.0] {
            let mut d = Detector::default();
            let sent = word(&mut d, hz, 100.0);
            assert_eq!(sent, (0..12).collect::<Vec<_>>(), "{hz}");
        }
        let mut d = Detector::default();
        for i in 0..6 {
            assert!(d.push(&vowel(i, 155.0, 200.0 * (i + 1) as f32)).is_empty());
        }
    }

    #[test]
    fn rejects_clicks_dc_hum_steady_tones_and_broadband_noise() {
        let mut seed = 7u32;
        for kind in 0..7 {
            let mut d = Detector::default();
            for i in 0..150 {
                let frame = match kind {
                    0 => [1800; 480],
                    5 => vowel(i, 60.0, 1500.0),
                    6 => vowel(i, 137.0, 1500.0),
                    1 => vowel(i, 50.0, 1500.0),
                    2 => vowel(i, 200.0, 1500.0),
                    3 => core::array::from_fn(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        (seed >> 20) as i16 - 2048
                    }),
                    _ => {
                        if i < 2 {
                            vowel(i, 150.0, 8000.0)
                        } else {
                            SILENCE
                        }
                    }
                };
                assert!(d.push(&frame).is_empty(), "{kind} at {i}");
            }
        }
    }
}
