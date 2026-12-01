use crate::device::Nvs;
use alloc::{string::String, vec::Vec};
use serde::{Deserialize, Serialize};

// OpenSky supplies an aircraft address and an optional callsign, with no flight-instance ID.
const FLIGHT_WINDOW: i64 = 18 * 3600;
const PERSISTED_FLIGHTS: usize = 128;
// Each compact JSON record fits in 56 bytes, including an 8-character callsign and i64 timestamp.
const MAX_HISTORY_BYTES: usize = PERSISTED_FLIGHTS * 56 + 2;

#[derive(Deserialize, Serialize)]
struct Alert {
    #[serde(rename = "a")]
    aircraft: String,
    #[serde(rename = "c")]
    callsign: Option<String>,
    #[serde(rename = "t")]
    last_seen: i64,
}

#[derive(Default)]
pub(super) struct History {
    // Most recently seen last. Keep all live entries in RAM and bound flash use.
    alerts: Vec<Alert>,
    dirty: bool,
    last_save: i64,
}

impl History {
    pub fn load(now: i64) -> Self {
        let alerts = Nvs::open(c"mosaic_flights", false)
            .and_then(|n| n.read_bounded(c"alerts", MAX_HISTORY_BYTES))
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            alerts,
            last_save: now,
            dirty: false,
        }
    }

    pub fn expire(&mut self, now: i64) {
        self.alerts.retain(|a| a.last_seen > now - FLIGHT_WINDOW);
    }

    pub fn was_announced(&mut self, aircraft: &str, callsign: Option<&str>, now: i64) -> bool {
        let found = self.alerts.iter().rposition(|a| {
            a.aircraft == aircraft
                && (callsign.is_none() || a.callsign.is_none() || a.callsign.as_deref() == callsign)
        });
        let Some(index) = found else { return false };
        let mut alert = self.alerts.remove(index);
        if alert.callsign.is_none() && callsign.is_some() {
            alert.callsign = callsign.map(String::from);
            self.dirty = true;
        }
        alert.last_seen = now;
        self.alerts.push(alert);
        true
    }

    pub fn record(&mut self, aircraft: String, callsign: Option<String>, now: i64) {
        self.alerts.push(Alert {
            aircraft,
            callsign,
            last_seen: now,
        });
        self.dirty = true;
    }

    pub fn save(&mut self, now: i64) {
        // Persist new alerts immediately after a scan. Checkpoint continuing sightings hourly.
        if self.alerts.is_empty() || (!self.dirty && now - self.last_save < 3600) {
            return;
        }
        let first = self.alerts.len().saturating_sub(PERSISTED_FLIGHTS);
        let recent = &self.alerts[first..];
        if Nvs::open(c"mosaic_flights", true).is_some_and(|n| n.store(c"alerts", Some(&recent))) {
            self.dirty = false;
            self.last_save = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_missing_callsigns_reappearances_and_different_flights() {
        let mut h = History::default();
        assert!(!h.was_announced("ABC123", None, 100));
        h.record("ABC123".into(), None, 100);
        assert!(h.was_announced("ABC123", Some("BTI123"), 130));
        assert!(h.was_announced("ABC123", None, 160));
        assert!(!h.was_announced("ABC123", Some("BTI456"), 190));
        h.record("ABC123".into(), Some("BTI456".into()), 190);
        assert!(h.was_announced("ABC123", Some("BTI123"), 3600));
        assert!(!h.was_announced("DEF456", Some("BTI123"), 3600));

        h.expire(190 + FLIGHT_WINDOW);
        assert!(!h.was_announced("ABC123", Some("BTI456"), 190 + FLIGHT_WINDOW));
        assert!(h.was_announced("ABC123", Some("BTI123"), 190 + FLIGHT_WINDOW));
    }
}
