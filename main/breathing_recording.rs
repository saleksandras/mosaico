// An opt-in, RAM-only recording. All times, including laptop markers, use the
// display tick at the board. The browser POST adds a small delay to each mark.
use crate::{
    breathing::{CalibrationIssue, Phase, Reading},
    pairing::Submission,
};
use alloc::{string::String, vec::Vec};
use core::fmt::Write;

const DURATION_MS: u32 = 120_000;
const MAX_SAMPLES: usize = 3_100; // 25 Hz for two minutes, plus scheduling margin.
const MAX_MARKS: usize = 256;

#[derive(Clone, Copy)]
struct Sample {
    ms: u32,
    raw: Option<[f32; 3]>,
    phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Inhale,
    Exhale,
    Pause,
}

impl Mark {
    fn name(self) -> &'static str {
        match self {
            Self::Inhale => "inhale",
            Self::Exhale => "exhale",
            Self::Pause => "pause",
        }
    }
}

#[derive(Default)]
pub(super) struct Recording {
    samples: Vec<Sample>,
    marks: Vec<(u32, Mark)>,
    started: Option<u32>,
    done: bool,
    tracking_started: bool,
    first_version: u64,
    latest_raw: Option<[f32; 3]>,
}

impl Recording {
    pub fn new() -> Option<Self> {
        let mut r = Self::default();
        r.samples.try_reserve_exact(MAX_SAMPLES).ok()?;
        r.marks.try_reserve_exact(MAX_MARKS).ok()?;
        Some(r)
    }

    pub fn sample(&mut self, now: u32, raw: Option<[f32; 3]>, phase: Phase) {
        self.latest_raw = raw;
        if self.done || self.started.is_none() && matches!(phase, Phase::Ready | Phase::Offline) {
            return;
        }
        let ms = now.wrapping_sub(*self.started.get_or_insert(now));
        if ms >= DURATION_MS || self.samples.len() >= MAX_SAMPLES {
            self.done = true;
            return;
        }
        self.tracking_started |= phase.tracking();
        self.samples.push(Sample { ms, raw, phase });
    }

    fn version(&self) -> u64 {
        self.first_version + self.marks.len() as u64
    }

    pub fn live(&self, reading: Reading) -> LiveReadings {
        let ms = self.samples.last().map_or(0, |s| s.ms);
        let from = self
            .samples
            .partition_point(|s| s.ms < ms.saturating_sub(WINDOW_MS));
        // Keep the latest value in each 120 ms bin. Copy only the display
        // resolution under the LVGL lock; format the chart on the HTTP task.
        let mut points = Vec::with_capacity((WINDOW_MS / 120 + 2) as usize);
        for bin in self.samples[from..].chunk_by(|a, b| a.ms / 120 == b.ms / 120) {
            let last = &bin[bin.len() - 1];
            points.push((last.ms, last.raw));
        }
        LiveReadings {
            reading,
            raw: self.latest_raw,
            ms,
            points,
            samples: self.samples.len(),
            marks: self.marks.len(),
            done: self.done,
        }
    }

    fn reset(&mut self) {
        self.first_version = self.version() + 1;
        self.samples.clear();
        self.marks.clear();
        self.started = None;
        self.done = false;
        self.tracking_started = false;
        self.latest_raw = None;
    }

    fn can_mark(&self, phase: Phase) -> bool {
        self.tracking_started
            && !matches!(
                phase,
                Phase::Ready | Phase::Settle | Phase::LearnIn(_) | Phase::LearnOut(_)
            )
    }

    fn next_breath(&self) -> Mark {
        match self.marks.last() {
            Some((_, Mark::Inhale)) => Mark::Exhale,
            _ => Mark::Inhale,
        }
    }

    pub fn page(&self, phase: Phase) -> String {
        use Phase::*;
        let mut html = String::from(include_str!("breathing_page.html"));
        if !self.done {
            // Guided cues advance on the board. Once marking begins leave the
            // controls in place until the session ends or the user taps one.
            let refresh_seconds = match phase {
                Settle | LearnIn(_) | LearnOut(_) => 1,
                Ready | Weak(_) | Moved | Offline => 8,
                _ => {
                    let elapsed = self.samples.last().map_or(0, |s| s.ms);
                    (DURATION_MS - elapsed).div_ceil(1000).max(1)
                }
            };
            let _ = write!(
                html,
                r#"<meta http-equiv="refresh" content="{refresh_seconds}">"#
            );
        }
        html.push_str(
            "</head><body><main><header><p>Mosaic</p><h1>Breathing session</h1></header><section>",
        );
        if self.done {
            let (missed, extra, matched, delay) = self.score();
            html.push_str("<h2>Session complete</h2>");
            if self.marks.iter().any(|(_, m)| *m != Mark::Pause) {
                html.push_str("<p>A matched turn is an inhale or exhale that both you and Mosaic marked around the same time.</p>");
                let _ = write!(
                    html,
                    "<dl><div><dt>Matched turns</dt><dd>{matched}</dd></div><div><dt>Missed turns</dt><dd>{missed}</dd></div><div><dt>Extra announcements</dt><dd>{extra}</dd></div></dl>"
                );
                if matched > 0 {
                    let _ = write!(
                        html,
                        "<p>Mean timing difference from your marks is {:+} ms.</p>",
                        delay / matched as i64
                    );
                }
            } else {
                html.push_str(
                    "<p>No inhale or exhale marks were recorded to compare with Mosaic.</p>",
                );
            }
            let _ = write!(
                html,
                r#"<p class="note">{} sensor samples recorded.</p><form method="post"><input type="hidden" name="n" value="{}"><button class="primary" name="action" value="csv">Download CSV</button></form>"#,
                self.samples.len(),
                self.version()
            );
        } else {
            let (heading, instruction) = match phase {
                Ready => (
                    "Calibrate your breathing",
                    "This session compares the breaths you mark with the movement Mosaic detects. Secure Mosaic against your lower ribs, then start calibration and follow three guided breaths.",
                ),
                Settle => (
                    "Get ready to breathe in",
                    "Let Mosaic settle against your ribs. Start your first inhale when you hear the cue.",
                ),
                LearnIn(_) => (
                    "Breathe in",
                    "Follow the cue on Mosaic. Your marking buttons will appear after the third breath.",
                ),
                LearnOut(_) => (
                    "Breathe out",
                    "Follow the cue on Mosaic. Your marking buttons will appear after the third breath.",
                ),
                Weak(CalibrationIssue::TooSmall) => (
                    "Little movement detected",
                    "Secure Mosaic against your lower ribs. Watch the live axes as you breathe, then retry calibration.",
                ),
                Weak(CalibrationIssue::IncompleteReturn) => (
                    "Exhale movement was unclear",
                    "Keep Mosaic in place through the whole exhale. Retry calibration when you're comfortable.",
                ),
                Weak(CalibrationIssue::DirectionChanged) => (
                    "Movement changed direction",
                    "Check that Mosaic stays in the same position for all three breaths, then retry calibration.",
                ),
                Moved => (
                    "Mosaic moved",
                    "Settle the board against your ribs and restart calibration when you're ready.",
                ),
                Offline => (
                    "Waiting for the motion sensor",
                    "Mosaic is waiting for accelerometer readings. This page updates when the sensor returns.",
                ),
                Still | Inhaling | Exhaling => (
                    "Mark your breathing",
                    "Tap Inhale as you start breathing in, Exhale as you start breathing out, and Pause when you stop. Mark what you feel, even if Mosaic announces it later.",
                ),
            };
            let _ = write!(html, "<h2>{heading}</h2><p>{instruction}</p>");
            if let LearnIn(n) | LearnOut(n) = phase {
                let _ = write!(
                    html,
                    r#"<p class="feedback">Calibration breath {n} of {total}</p><progress aria-label="Calibration breath" value="{n}" max="{total}"></progress>"#,
                    total = crate::breathing::BREATHS
                );
            }
            if matches!(phase, Settle | LearnIn(_) | LearnOut(_) | Offline) {
                html.push_str(r#"<p class="note"><a href="">Refresh cue</a></p>"#);
            }
            let _ = write!(
                html,
                r#"<form method="post"><input type="hidden" name="n" value="{}">"#,
                self.version()
            );
            if matches!(phase, Ready | Weak(_) | Moved) {
                let label = if phase == Ready {
                    "Start calibration"
                } else {
                    "Restart calibration"
                };
                let _ = write!(
                    html,
                    r#"<button class="primary" name="action" value="start">{label}</button>"#
                );
            }
            if self.can_mark(phase) {
                if !phase.tracking() {
                    html.push_str(
                        "<p>You can still mark your own breaths while tracking is interrupted.</p>",
                    );
                }
                html.push_str(r#"<div class="marks">"#);
                for (mark, label) in [
                    (Mark::Inhale, "Inhale"),
                    (Mark::Exhale, "Exhale"),
                    (Mark::Pause, "Pause"),
                ] {
                    let class = if mark == Mark::Pause { "pause" } else { "mark" };
                    let _ = write!(
                        html,
                        r#"<button class="{class}" name="action" value="{}">{label}</button>"#,
                        mark.name()
                    );
                }
                html.push_str("</div>");
                if let Some((ms, mark)) = self.marks.last() {
                    let _ = write!(
                        html,
                        r#"<p class="feedback" role="status">Saved {} at {:.1} seconds.</p>"#,
                        mark.name(),
                        *ms as f32 / 1000.0
                    );
                }
                let _ = write!(
                    html,
                    r##"<p class="note"><a href="#keyboard">Use Enter to alternate breaths</a></p><button class="keyboard" id="keyboard" name="action" value="next">Press Enter to mark {}</button>"##,
                    self.next_breath().name()
                );
            }
            if self.started.is_some() || phase != Ready {
                html.push_str(r#"<button class="finish" name="action" value="finish">Finish session</button>"#);
            }
            html.push_str("</form>");
        }
        html.push_str("</section>");
        let _ = write!(
            html,
            r#"<form method="post"><input type="hidden" name="n" value="{}"><button name="action" value="ask-reset">Start over</button></form>"#,
            self.version()
        );
        if !self.done {
            html.push_str(r#"<iframe src="?readings" title="Live sensor readings"></iframe>"#);
        }
        html.push_str("</main></body></html>");
        html
    }

    // Only the small interactive page is generated under the display lock.
    // CSV formatting and transmission use an immutable snapshot on the server task.
    pub fn submit(
        &mut self,
        phase: Phase,
        now: u32,
        data: &[u8],
    ) -> Result<Response, &'static str> {
        let (version, action) = core::str::from_utf8(data)
            .ok()
            .and_then(|s| s.strip_prefix("n="))
            .and_then(|s| s.split_once("&action="))
            .ok_or("Use the session buttons.")?;
        // A refresh, double submission or older tab may repeat a mark.
        if version.parse::<u64>().ok() != Some(self.version()) {
            return Ok(Response::Refresh);
        }
        match action {
            "ask-reset" => {
                let mut html = String::from(include_str!("breathing_page.html"));
                let _ = write!(
                    html,
                    r#"</head><body><main><section><h1>Start over?</h1><p>This clears all samples, breath marks, and calibration from this recording. You can start again using the same link.</p><form method="post"><input type="hidden" name="n" value="{}"><button class="primary" name="action" value="reset">Clear recording</button></form><p><a href="">Keep this recording</a></p></section></main></body></html>"#,
                    self.version()
                );
                return Ok(Response::Page(html));
            }
            "reset" => {
                self.reset();
                return Ok(Response::Reset);
            }
            "csv" if self.done => {
                return Ok(Response::Download(Self {
                    samples: self.samples.clone(),
                    marks: self.marks.clone(),
                    ..Self::default()
                }));
            }
            _ => {}
        }
        if !self.done {
            if action == "start" {
                return Ok(
                    if matches!(phase, Phase::Ready | Phase::Weak(_) | Phase::Moved) {
                        Response::Calibrate
                    } else {
                        Response::Refresh
                    },
                );
            } else if action == "finish" {
                self.done = true;
            } else {
                let mark = match action {
                    "inhale" => Mark::Inhale,
                    "exhale" => Mark::Exhale,
                    "pause" => Mark::Pause,
                    "next" => self.next_breath(),
                    _ => return Err("Unknown breath marker."),
                };
                if !self.can_mark(phase) {
                    return Ok(Response::Refresh);
                }
                self.marks
                    .push((now.wrapping_sub(self.started.unwrap()), mark));
                if self.marks.len() == MAX_MARKS {
                    self.done = true;
                }
            }
        }
        Ok(if action == "next" && !self.done {
            Response::Keyboard
        } else {
            Response::Refresh
        })
    }

    // Assign each announcement to the current marked interval. A small allowance
    // permits the observer to mark a turn shortly after Mosaic announces it.
    fn score(&self) -> (usize, usize, usize, i64) {
        let mut matched = 0;
        let mut extra = 0;
        let mut delay = 0_i64;
        let mut last_match = None;
        let mut previous = Phase::Ready;
        for sample in &self.samples {
            if sample.phase == previous {
                continue;
            }
            previous = sample.phase;
            let turn = match sample.phase {
                Phase::Inhaling => Mark::Inhale,
                Phase::Exhaling => Mark::Exhale,
                _ => continue,
            };
            let next = self.marks.partition_point(|(ms, _)| *ms <= sample.ms + 350);
            let Some(index) = next.checked_sub(1) else {
                continue;
            };
            let (ms, mark) = self.marks[index];
            let lag = i64::from(sample.ms) - i64::from(ms);
            if mark == turn && last_match != Some(index) && lag <= 2000 {
                matched += 1;
                last_match = Some(index);
                delay += lag;
            } else {
                extra += 1;
            }
        }
        let turns = self.marks.iter().filter(|(_, m)| *m != Mark::Pause).count();
        (turns - matched, extra, matched, delay)
    }

    fn csv(&self) -> String {
        let mut csv = String::from("time_ms,event,x_g,y_g,z_g,detected_phase,reference\n");
        let mut marks = self.marks.iter().peekable();
        let write_mark = |s: &mut String, (ms, mark): &(u32, Mark)| {
            let _ = writeln!(s, "{ms},mark,,,,,{}", mark.name());
        };
        for s in &self.samples {
            while marks.peek().is_some_and(|(ms, _)| *ms <= s.ms) {
                write_mark(&mut csv, marks.next().unwrap());
            }
            if let Some([x, y, z]) = s.raw {
                let _ = writeln!(csv, "{},sample,{x:.6},{y:.6},{z:.6},{},", s.ms, s.phase);
            } else {
                let _ = writeln!(csv, "{},sample,,,,{},", s.ms, s.phase);
            }
        }
        for mark in marks {
            write_mark(&mut csv, mark);
        }
        csv
    }
}

const WINDOW_MS: u32 = 8_000;

pub(super) struct LiveReadings {
    reading: Reading,
    raw: Option<[f32; 3]>,
    ms: u32,
    points: Vec<(u32, Option<[f32; 3]>)>,
    samples: usize,
    marks: usize,
    done: bool,
}

impl LiveReadings {
    fn html(&self) -> String {
        use Phase::*;
        let mut html = String::from(include_str!("breathing_page.html"));
        if !self.done {
            html.push_str(r#"<meta http-equiv="refresh" content="1">"#);
        }
        html.push_str(r#"</head><body class="live"><h2>Live readings</h2>"#);
        let phase = match self.reading.phase {
            Ready => "Ready",
            Settle => "Settling",
            LearnIn(_) => "Guided inhale",
            LearnOut(_) => "Guided exhale",
            Inhaling => "Inhaling",
            Exhaling => "Exhaling",
            Still => "No clear movement",
            Weak(_) => "Calibration incomplete",
            Moved => "Board moved",
            Offline => "Sensor unavailable",
        };
        let _ = write!(html, r#"<p>{phase}"#);
        if let Some(mg) = self.reading.mg {
            let _ = write!(html, " · Motion {mg:+} mg");
        }
        html.push_str("</p>");
        if let Some(raw) = self.raw.filter(|_| self.reading.phase != Offline) {
            html.push_str(r#"<dl class="axes">"#);
            for ((axis, color), value) in AXES.iter().zip(raw) {
                let _ = write!(
                    html,
                    r#"<div><dt style="color:{color}">{axis}</dt><dd>{value:.4} g</dd></div>"#
                );
            }
            html.push_str("</dl>");
        } else {
            html.push_str("<p>Waiting for an accelerometer sample.</p>");
        }
        self.chart(&mut html);
        let _ = write!(
            html,
            r#"<p class="note">{:.1} s recorded · {} sample{} · {} mark{}</p></body></html>"#,
            self.ms as f32 / 1000.,
            self.samples,
            if self.samples == 1 { "" } else { "s" },
            self.marks,
            if self.marks == 1 { "" } else { "s" }
        );
        html
    }

    fn chart(&self, html: &mut String) {
        let Some(base) = self.points.iter().find_map(|(_, raw)| *raw) else {
            return;
        };
        let mut range = 4_f32;
        for raw in self.points.iter().filter_map(|(_, raw)| *raw) {
            for i in 0..3 {
                range = range.max(((raw[i] - base[i]) * 1000.).abs());
            }
        }
        let range = libm::ceilf(range);
        html.push_str(r##"<svg viewBox="0 0 320 60" preserveAspectRatio="none" role="img" aria-label="Recent change in X, Y and Z acceleration"><path d="M0 30H320" stroke="#bccbc3"/>"##);
        for (i, (_, color)) in AXES.iter().enumerate() {
            let _ = write!(
                html,
                r#"<path fill="none" stroke="{color}" stroke-width="1.8" d=""#
            );
            let mut command = 'M';
            for &(ms, raw) in &self.points {
                if let Some(raw) = raw {
                    let x = 320 - (self.ms - ms) * 320 / WINDOW_MS;
                    let y = libm::roundf(30. - (raw[i] - base[i]) * 1000. * 28. / range) as i32;
                    let _ = write!(html, "{command}{x} {y}");
                    command = 'L';
                } else {
                    command = 'M';
                }
            }
            html.push_str(r#""/>"#);
        }
        let _ = write!(
            html,
            r#"</svg><p class="note">Axis change over 8 s · scale ±{range:.0} mg</p>"#
        );
    }
}

const AXES: [(&str, &str); 3] = [("X", "#166453"), ("Y", "#9d410b"), ("Z", "#4355ac")];

pub(super) enum Response {
    Page(String),
    Readings(LiveReadings),
    Calibrate,
    Reset,
    Refresh,
    Keyboard,
    Download(Recording),
}

impl Response {
    pub fn submission(self) -> Submission {
        match self {
            Self::Page(html) => Submission::Preview(html),
            Self::Readings(live) => Submission::Readings(live.html()),
            Self::Reset | Self::Calibrate | Self::Refresh => Submission::Redirect(""),
            Self::Keyboard => Submission::Redirect("#keyboard"),
            Self::Download(r) => Submission::Csv {
                filename: "breathing-session.csv",
                data: r.csv(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phase::*;
    const RAW: Option<[f32; 3]> = Some([0.01, 0.02, 0.99]);

    #[test]
    fn clearing_active_or_finished_recordings_invalidates_old_forms_and_restarts_the_clock() {
        for finish_first in [false, true] {
            let mut r = Recording::new().unwrap();
            r.sample(10, RAW, Still);
            r.submit(Still, 20, b"n=0&action=inhale").unwrap();
            if finish_first {
                r.submit(Still, 30, b"n=1&action=finish").unwrap();
            }
            assert!(r.page(Still).contains("Start over"));
            let Ok(Response::Page(confirm)) = r.submit(Still, 40, b"n=1&action=ask-reset") else {
                panic!()
            };
            assert!(confirm.contains("Keep this recording"));
            assert_eq!((r.samples.len(), r.marks.len()), (1, 1));
            assert!(matches!(
                r.submit(Still, 50, b"n=1&action=reset"),
                Ok(Response::Reset)
            ));
            assert!(r.samples.is_empty() && r.marks.is_empty() && r.latest_raw.is_none());
            assert!(!r.done && !r.tracking_started && r.started.is_none());
            assert_eq!(r.score(), (0, 0, 0, 0));
            for old in [
                b"n=1&action=reset".as_slice(),
                b"n=0&action=inhale",
                b"n=1&action=finish",
            ] {
                assert!(matches!(r.submit(Ready, 60, old), Ok(Response::Refresh)));
            }
            r.sample(200_000, RAW, Ready);
            assert!(r.samples.is_empty());
            assert!(matches!(
                r.submit(Ready, 200_020, b"n=2&action=start"),
                Ok(Response::Calibrate)
            ));
            r.sample(200_040, RAW, Settle);
            assert!(r.csv().contains("0,sample,"));
            assert!(!r.csv().contains(",mark,"));
        }
    }

    #[test]
    fn live_panel_previews_axes_before_start_and_tracks_sensor_loss_and_the_rolling_window() {
        let mut r = Recording::new().unwrap();
        r.sample(0, RAW, Ready);
        let preview = r.live(Reading::default()).html();
        assert!(preview.contains("0.0100 g") && preview.contains("0 samples"));
        for now in (100..=12100).step_by(40) {
            r.sample(now, RAW, Still);
        }
        let shown = Reading {
            phase: Inhaling,
            mg: Some(11),
            ..Reading::default()
        };
        let live = r.live(shown);
        assert!(live.points.len() <= 68 && live.points[0].0 >= 4000);
        let html = live.html();
        assert!(
            html.contains("Motion +11 mg") && html.contains("301 samples") && html.contains("<svg")
        );
        r.sample(12140, None, Offline);
        let offline = r
            .live(Reading {
                phase: Offline,
                ..Reading::default()
            })
            .html();
        assert!(offline.contains("Sensor unavailable") && !offline.contains("0.0100 g"));
    }

    #[test]
    fn page_offers_actions_for_the_current_phase_and_accepts_each_marker_independently() {
        let mut r = Recording::new().unwrap();
        let initial = r.page(Ready);
        assert!(initial.contains("Start calibration"));
        assert!(!initial.contains(r#"value="inhale""#));
        assert!(!initial.contains("Finish session"));
        assert!(matches!(
            r.submit(Ready, 0, b"n=0&action=start"),
            Ok(Response::Calibrate)
        ));
        assert!(matches!(
            r.submit(Settle, 40, b"n=0&action=start"),
            Ok(Response::Refresh)
        ));
        assert!(r.page(LearnOut(2)).contains("Calibration breath 2 of 3"));
        assert!(!r.page(LearnIn(3)).contains(r#"value="pause""#));
        assert!(
            r.page(Weak(CalibrationIssue::TooSmall))
                .contains("Restart calibration")
        );
        assert!(!r.page(Offline).contains(r#"value="start""#));
        r.sample(1000, RAW, Still);
        let live = r.page(Still);
        assert!(!live.contains("autofocus"));
        assert!(live.contains("Press Enter to mark inhale"));
        for (now, body) in [
            (1100, b"n=0&action=exhale".as_slice()),
            (1200, b"n=1&action=pause"),
            (1300, b"n=2&action=inhale"),
        ] {
            assert!(matches!(r.submit(Still, now, body), Ok(Response::Refresh)));
        }
        assert_eq!(r.marks.len(), 3);
        assert!(r.page(Still).contains("Saved inhale"));
        assert!(r.page(Still).contains("Press Enter to mark exhale"));
        assert!(matches!(
            r.submit(Still, 1350, b"n=3&action=next"),
            Ok(Response::Keyboard)
        ));
        assert!(r.page(Still).contains("Saved exhale"));
        r.submit(Still, 1400, b"n=4&action=finish").unwrap();
        assert!(r.page(Still).contains("Download CSV"));
        assert!(!r.page(Still).contains(r#"value="inhale""#));
    }

    #[test]
    fn laptop_marks_and_samples_share_a_clock_and_refresh_cannot_duplicate_marks() {
        let mut r = Recording::new().unwrap();
        let start = u32::MAX - 300;
        r.sample(start - 50, RAW, Ready);
        r.sample(start, RAW, Settle);
        assert!(matches!(
            r.submit(Settle, start, b"n=0&action=inhale"),
            Ok(Response::Refresh)
        ));
        assert!(r.marks.is_empty());
        r.sample(start + 50, RAW, Still);
        r.submit(Still, start + 100, b"n=0&action=inhale").unwrap();
        r.submit(Still, start + 140, b"n=0&action=inhale").unwrap();
        r.sample(start + 250, RAW, Inhaling);
        r.sample(start.wrapping_add(980), RAW, Exhaling);
        r.submit(Still, start.wrapping_add(1000), b"n=1&action=exhale")
            .unwrap();
        r.submit(Still, start.wrapping_add(2000), b"n=2&action=inhale")
            .unwrap();
        r.submit(Still, start.wrapping_add(4000), b"n=3&action=pause")
            .unwrap();
        r.sample(start.wrapping_add(4300), RAW, Still);
        r.sample(start.wrapping_add(4600), RAW, Inhaling);
        r.sample(start.wrapping_add(4700), None, Offline);
        r.submit(Still, start.wrapping_add(5000), b"n=4&action=finish")
            .unwrap();
        assert_eq!(r.score(), (1, 1, 2, 130));
        let Response::Download(snapshot) = r.submit(Still, 0, b"n=4&action=csv").unwrap() else {
            panic!()
        };
        let csv = snapshot.csv();
        assert!(
            csv.contains("100,mark,,,,,inhale\n250,sample,0.010000,0.020000,0.990000,Inhaling,")
        );
        assert!(csv.contains("4700,sample,,,,Offline,"));
        assert_eq!(csv.lines().filter(|s| s.contains(",mark,")).count(), 4);
        assert!(csv.lines().all(|s| s.split(',').count() == 7));
    }

    #[test]
    fn marks_match_complete_turns_in_a_simulated_seated_session() {
        use crate::breathing::Breathing;
        let mut detector = Breathing::default();
        detector.tap();
        let mut r = Recording::new().unwrap();
        let mut tick = 0u32;
        // A smooth change in inclination across X and Y, sensor ripple, and a
        // small out-of-plane shift at the end of the marked pause.
        let mut segment = |r: &mut Recording, n: u32, start: f32, end: f32, shift: f32| {
            let from = tick;
            for step in 1..=n {
                let fraction = step as f32 / n as f32;
                let tilt = start
                    + (end - start) * (1.0 - libm::cosf(fraction * core::f32::consts::PI)) * 0.5;
                let jitter = 0.0004 * libm::sinf(tick as f32 * 0.022);
                let raw = [
                    -0.6 * tilt + jitter + shift * fraction,
                    0.8 * tilt,
                    libm::sqrtf(1.0 - tilt * tilt),
                ];
                let reading = detector.sample(tick, raw);
                r.sample(tick, Some(raw), reading.phase);
                tick += 40;
            }
            from
        };
        segment(&mut r, 66, 0., 0., 0.);
        for _ in 0..3 {
            segment(&mut r, 80, 0., 0.010, 0.);
            segment(&mut r, 80, 0.010, 0., 0.);
        }
        assert!(r.tracking_started);
        for span in [0.010, 0.005, 0.008] {
            let inhale = segment(&mut r, 52, 0., span, 0.);
            let exhale = segment(&mut r, 72, span, 0., 0.);
            r.marks
                .extend([(inhale, Mark::Inhale), (exhale, Mark::Exhale)]);
        }
        let pause = segment(&mut r, 60, 0., 0., 0.);
        r.marks.push((pause, Mark::Pause));
        segment(&mut r, 40, 0., 0., 0.040);
        assert_eq!(r.samples.last().unwrap().phase, Moved);
        let (missed, extra, matched, _) = r.score();
        let turns: Vec<_> = r
            .samples
            .windows(2)
            .filter(|w| w[0].phase != w[1].phase)
            .map(|w| (w[1].ms, w[1].phase))
            .collect();
        assert_eq!((missed, extra, matched), (0, 0, 6), "{turns:?}");
    }

    #[test]
    fn stops_after_two_minutes_and_preserves_the_download() {
        let mut r = Recording::new().unwrap();
        r.sample(10, RAW, Settle);
        r.sample(10 + DURATION_MS, RAW, Still);
        r.sample(11 + DURATION_MS, RAW, Exhaling);
        assert!(r.done);
        assert_eq!(r.samples.len(), 1);
        assert!(r.page(Still).contains("Download CSV"));
        assert!(matches!(
            r.submit(Still, 999, b"n=0&action=csv"),
            Ok(Response::Download(_))
        ));
    }
}
