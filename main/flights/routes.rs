use super::api;
use alloc::{format, string::String, vec::Vec};
use serde_json::Value;

struct Airport {
    code: String,
    place: Option<String>,
}

impl Airport {
    fn parse(value: &Value) -> Option<Self> {
        let code = [("iata_code", 3), ("icao_code", 4)]
            .into_iter()
            .find_map(|(key, len)| {
                let code = value.get(key)?.as_str()?.trim();
                (code.len() == len && code.bytes().all(|b| b.is_ascii_alphanumeric()))
                    .then(|| code.to_ascii_uppercase())
            })?;
        // The dashboard font covers printable ASCII. '#' starts an LVGL color directive.
        let place = ["municipality", "name"].into_iter().find_map(|key| {
            let s = value.get(key)?.as_str()?.trim();
            (!s.is_empty() && s.bytes().all(|b| (b' '..=b'~').contains(&b) && b != b'#'))
                .then(|| String::from(s))
        });
        Some(Self { code, place })
    }

    fn label(&self) -> String {
        match &self.place {
            Some(place) => format!("{}  {place}", self.code),
            None => self.code.clone(),
        }
    }
}

pub(super) struct Route {
    origin: Airport,
    destination: Airport,
}

impl Route {
    fn parse(bytes: &[u8], callsign: &str) -> Option<Self> {
        let json: Value = serde_json::from_slice(bytes).ok()?;
        let route = json.get("response")?.get("flightroute")?;
        if !["callsign", "callsign_icao", "callsign_iata"]
            .iter()
            .any(|key| {
                route
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.eq_ignore_ascii_case(callsign))
            })
        {
            return None;
        }
        Some(Self {
            origin: Airport::parse(route.get("origin")?)?,
            destination: Airport::parse(route.get("destination")?)?,
        })
    }

    pub fn origin_label(&self) -> String {
        format!("From  {}", self.origin.label())
    }

    pub fn destination_label(&self) -> String {
        format!("To  {}", self.destination.label())
    }

    pub fn short(&self) -> String {
        format!("{} to {}", self.origin.code, self.destination.code)
    }
}

pub(super) fn eligible(callsign: &str) -> bool {
    callsign.bytes().any(|b| b.is_ascii_alphanumeric())
        && callsign
            .bytes()
            .all(|b| b == b' ' || b.is_ascii_alphanumeric())
}

pub(super) enum Lookup {
    Found(Route),
    Unknown,
    Retry(i64),
}

pub(super) fn lookup(callsign: &str) -> Lookup {
    let compact: String = callsign.split_ascii_whitespace().collect();
    let path = format!("/v0/callsign/{compact}");
    match api::get(c"api.adsbdb.com", &path, 8192) {
        Ok(bytes) => Route::parse(&bytes, &compact).map_or(Lookup::Unknown, Lookup::Found),
        Err(e) if e.status == Some(404) => Lookup::Unknown,
        Err(e) => Lookup::Retry(e.retry_secs),
    }
}

pub(super) struct Entry {
    callsign: String,
    pub route: Option<Route>,
    expires: i64,
}

#[derive(Default)]
pub(super) struct Cache {
    entries: Vec<Entry>,
    pub next_request: i64,
}

impl Cache {
    pub fn expire(&mut self, now: i64) -> bool {
        let count = self.entries.len();
        self.entries.retain(|entry| entry.expires > now);
        self.entries.len() != count
    }

    pub fn get(&self, callsign: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.callsign == callsign)
    }

    pub fn remember(&mut self, callsign: String, result: Lookup, now: i64) {
        let (route, ttl, delay) = match result {
            Lookup::Found(route) => (Some(route), 6 * 3600, 2),
            Lookup::Unknown => (None, 3600, 2),
            Lookup::Retry(secs) => (None, secs, secs),
        };
        if self.entries.len() == 128 {
            self.entries.remove(0);
        }
        self.entries.push(Entry {
            callsign,
            route,
            expires: now + ttl,
        });
        self.next_request = now + delay;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_airports_in_order_using_supported_characters() {
        let body = r#"{"response":{"flightroute":{"callsign":"SK40","callsign_icao":"SAS40",
            "origin":{"iata_code":"vno","icao_code":"EYVI","municipality":"Vilnius"},
            "destination":{"iata_code":null,"icao_code":"EKCH","municipality":"København"}}}}"#;
        let route = Route::parse(body.as_bytes(), "SAS40").unwrap();
        assert_eq!(route.origin_label(), "From  VNO  Vilnius");
        assert_eq!(route.destination_label(), "To  EKCH");
        assert_eq!(route.short(), "VNO to EKCH");
        assert!(Route::parse(body.as_bytes(), "SAS41").is_none());
        assert!(Route::parse(br#"{"response":"unknown callsign"}"#, "SAS40").is_none());
        assert!(!eligible("   "));
        assert!(!eligible("AB/C123"));
        assert!(eligible("SAS 40"));
    }

    #[test]
    fn caches_unknown_callsigns_and_observes_provider_backoff() {
        let mut cache = Cache::default();
        cache.remember("BTI1".into(), Lookup::Unknown, 100);
        assert!(cache.get("BTI1").unwrap().route.is_none());
        assert!(cache.get("BTI12").is_none());
        cache.remember("BTI12".into(), Lookup::Retry(120), 110);
        assert_eq!(cache.next_request, 230);
        assert!(!cache.expire(229));
        assert!(cache.expire(230));
        assert!(cache.get("BTI12").is_none());
        assert!(cache.get("BTI1").unwrap().route.is_none());
        assert!(cache.expire(3700));
        assert!(cache.get("BTI1").is_none());
    }
}
