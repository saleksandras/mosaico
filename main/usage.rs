//! Device-local estimates. Store aggregate counts only, never prompts or replies.
use crate::{dashboard, device::Nvs};
use core::sync::atomic::{AtomicBool, Ordering};
use serde::{Deserialize, Serialize};

// Standard USD per million tokens, expressed as nanodollars per token.
// https://developers.openai.com/api/docs/pricing (2026-12-17)
#[derive(Clone, Copy)]
pub(crate) enum Model {
    RealtimeMini,
    Sol,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Details {
    audio_tokens: u64,
    cached_tokens: u64,
    cached_tokens_details: Option<Cached>,
}

#[derive(Deserialize)]
struct Cached {
    #[serde(default)]
    audio_tokens: u64,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u32,
    output_tokens: u32,
    #[serde(default, alias = "input_tokens_details")]
    input_token_details: Details,
    #[serde(default)]
    output_token_details: Details,
}

#[derive(Deserialize)]
struct Terminal {
    response: Response,
}

#[derive(Deserialize)]
struct Response {
    usage: Usage,
}

// Parse metering separately so unexpected metadata never breaks a reply.
fn estimate(model: Model, event: &[u8]) -> Option<u64> {
    let u = serde_json::from_slice::<Terminal>(event)
        .ok()?
        .response
        .usage;
    let input = u64::from(u.input_tokens);
    let output = u64::from(u.output_tokens);
    let d = u.input_token_details;
    let cached = d.cached_tokens;
    match model {
        Model::Sol => Some(input.checked_sub(cached)? * 2000 + cached * 100 + output * 10000),
        Model::RealtimeMini => {
            // Voice sessions have only text and audio. Remaining output tokens
            // include reasoning and are already counted in the total.
            let audio = d.audio_tokens;
            let spoken = u.output_token_details.audio_tokens;
            let cached_audio = d.cached_tokens_details.map_or(0, |c| c.audio_tokens);
            let cached_text = cached.checked_sub(cached_audio)?;
            let text = input.checked_sub(audio)?.checked_sub(cached_text)?;
            Some(
                text * 600
                    + cached_text * 60
                    + audio.checked_sub(cached_audio)? * 10000
                    + cached_audio * 300
                    + spoken * 20000
                    + output.checked_sub(spoken)? * 2400,
            )
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub(crate) struct Totals {
    pub questions: u32,
    pub nanos: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Ledger {
    date: i32,
    pub today: Totals,
    pub month: Totals,
}

impl Ledger {
    fn at(mut self, date: i32) -> Self {
        if self.date / 100 != date / 100 {
            self.month = Totals::default();
        }
        if self.date != date {
            self.today = Totals::default();
        }
        self.date = date;
        self
    }

    fn add(&mut self, nanos: u64) {
        for t in [&mut self.today, &mut self.month] {
            t.questions = t.questions.saturating_add(1);
            t.nanos = t.nanos.saturating_add(nanos);
        }
    }
}

const NS: &core::ffi::CStr = c"mosaic_usage";
const KEY: &core::ffi::CStr = c"totals_v1";
pub(crate) static CHANGED: AtomicBool = AtomicBool::new(false);
pub(crate) static INCOMPLETE: AtomicBool = AtomicBool::new(false);

fn load(db: &Nvs, date: i32) -> Option<Ledger> {
    let ledger: Ledger = match db.read_checked(KEY, 512).ok()? {
        Some(bytes) => serde_json::from_slice(&bytes).ok()?,
        None => Ledger::default(),
    };
    Some(ledger.at(date))
}

pub(crate) fn snapshot(date: i32) -> Option<Ledger> {
    load(&Nvs::open(NS, true)?, date)
}

// Session::start serializes voice and text workers. Only that worker writes.
pub(crate) fn record(model: Model, event: &[u8]) {
    let saved = (|| {
        let nanos = estimate(model, event)?;
        let date = dashboard::local_date()?;
        let db = Nvs::open(NS, true)?;
        let mut ledger = load(&db, date)?;
        ledger.add(nanos);
        db.store(KEY, Some(&ledger)).then_some(())
    })();
    if saved.is_none() {
        INCOMPLETE.store(true, Ordering::Relaxed);
    }
    CHANGED.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_voice_text_audio_and_cached_tokens_once() {
        let event = br#"{"response":{"usage":{"input_tokens":150,"output_tokens":220,
          "input_token_details":{"audio_tokens":50,"cached_tokens":30,"cached_tokens_details":{"audio_tokens":10}},
          "output_token_details":{"audio_tokens":200,"text_tokens":15,"reasoning_tokens":5}}}}"#;
        assert_eq!(estimate(Model::RealtimeMini, event), Some(4_500_200));
    }

    #[test]
    fn text_cache_and_missing_or_invalid_usage() {
        let data = br#"{"response":{"usage":{"input_tokens":100,"output_tokens":10,"input_tokens_details":{"cached_tokens":20}}}}"#;
        assert_eq!(estimate(Model::Sol, data), Some(262_000));
        assert_eq!(estimate(Model::Sol, b"{}"), None);
        let invalid = br#"{"response":{"usage":{"input_tokens":1,"output_tokens":0,"input_token_details":{"audio_tokens":2}}}}"#;
        assert_eq!(estimate(Model::RealtimeMini, invalid), None);
    }

    #[test]
    fn persisted_totals_roll_over_on_local_day_month_and_year() {
        let mut ledger = Ledger::default().at(20261230);
        ledger.add(11);
        ledger.add(12);
        let bytes = serde_json::to_vec(&ledger).unwrap();
        let mut next = serde_json::from_slice::<Ledger>(&bytes)
            .unwrap()
            .at(20261231);
        assert_eq!(next.today, Totals::default());
        assert_eq!(
            next.month,
            Totals {
                questions: 2,
                nanos: 23
            }
        );
        next.add(4);
        assert_eq!(next.today.questions, 1);
        assert_eq!(next.month.nanos, 27);
        let jan = next.at(20270101);
        assert_eq!(jan.today, Totals::default());
        assert_eq!(jan.month, Totals::default());
    }
}
