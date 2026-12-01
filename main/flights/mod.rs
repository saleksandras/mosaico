mod alerts;
mod api;
mod routes;
mod settings;
pub(crate) mod ui;

use alloc::{format, string::String, vec, vec::Vec};
use core::fmt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const EARTH_KM: f64 = 6371.0;
const POSITION_LIFETIME: i64 = 40;
const QUIET_INTERVAL_SECS: i64 = 120;
const NEARBY_INTERVAL_SECS: i64 = 30;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Location {
    lat: f64,
    lon: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    lamin: f64,
    lomin: f64,
    lamax: f64,
    lomax: f64,
}

impl fmt::Display for Bounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lamin={:.4}&lomin={:.4}&lamax={:.4}&lomax={:.4}",
            self.lamin, self.lomin, self.lamax, self.lomax
        )
    }
}

impl Location {
    fn valid(self) -> bool {
        (-90.0..=90.0).contains(&self.lat) && (-180.0..=180.0).contains(&self.lon)
    }

    // Enclose the circle in WGS84 degrees and round outward at the precision used in the request.
    fn bounds(self, radius: u8) -> Vec<Bounds> {
        let angle = f64::from(radius) / EARTH_KM;
        let north = (self.lat + angle.to_degrees()).min(90.0);
        let south = (self.lat - angle.to_degrees()).max(-90.0);
        let up = |v| libm::ceil(v * 10_000.0) / 10_000.0;
        let down = |v| libm::floor(v * 10_000.0) / 10_000.0;
        let rect = |west, east| Bounds {
            lamin: down(south),
            lomin: down(west),
            lamax: up(north),
            lomax: up(east),
        };
        if north == 90.0 || south == -90.0 {
            return vec![rect(-180.0, 180.0)];
        }
        let span =
            libm::asin((libm::sin(angle) / libm::cos(self.lat.to_radians())).min(1.0)).to_degrees();
        let (west, east) = (self.lon - span, self.lon + span);
        if west < -180.0 {
            vec![rect(west + 360.0, 180.0), rect(-180.0, east)]
        } else if east > 180.0 {
            vec![rect(west, 180.0), rect(-180.0, east - 360.0)]
        } else {
            vec![rect(west, east)]
        }
    }

    fn distance(self, other: Self) -> f64 {
        let hav = |delta: f64| {
            let s = libm::sin(delta.to_radians() / 2.0);
            s * s
        };
        let a = hav(other.lat - self.lat)
            + libm::cos(self.lat.to_radians())
                * libm::cos(other.lat.to_radians())
                * hav(other.lon - self.lon);
        2.0 * EARTH_KM * libm::asin(libm::sqrt(a.clamp(0.0, 1.0)))
    }
}

#[derive(Clone)]
struct Plane {
    icao24: String,
    callsign: Option<String>,
    category: Option<&'static str>,
    altitude_m: Option<i32>,
    distance: f64,
    expires: i64,
}

impl Plane {
    fn identifier(&self) -> &str {
        self.callsign.as_deref().unwrap_or(&self.icao24)
    }

    fn details(&self) -> String {
        match (self.category, self.altitude_m) {
            (Some(category), Some(m)) => format!("{category}  |  {m} m"),
            (Some(category), None) => category.into(),
            (None, Some(m)) => format!("Altitude {m} m"),
            (None, None) => String::new(),
        }
    }

    fn from_state(state: &Value, center: Location, radius: u8, now: i64) -> Option<Self> {
        // OpenSky state vectors are positional arrays. A recent last_contact (4)
        // can belong to a non-position message; use time_position (3) for expiry.
        let row = state.as_array()?;
        if row.get(8)?.as_bool()? {
            return None;
        }
        let seen = row.get(3)?.as_i64()?;
        if seen <= now - POSITION_LIFETIME || seen > now + 5 {
            return None;
        }
        let location = Location {
            lon: row.get(5)?.as_f64()?,
            lat: row.get(6)?.as_f64()?,
        };
        if !location.valid() {
            return None;
        }
        let distance = center.distance(location);
        if distance > f64::from(radius) {
            return None;
        }
        let address = row.first()?.as_str()?;
        if address.len() != 6 || !address.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let callsign = row
            .get(1)?
            .as_str()
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 8
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'-')
            })
            .map(str::to_ascii_uppercase);
        let category = match row.get(17).and_then(Value::as_u64) {
            Some(2) => Some("Light aircraft"),
            Some(3) => Some("Small aircraft"),
            Some(4) => Some("Large aircraft"),
            Some(5) => Some("High-vortex aircraft"),
            Some(6) => Some("Heavy aircraft"),
            Some(7) => Some("High-performance aircraft"),
            Some(8) => Some("Rotorcraft"),
            Some(9) => Some("Glider"),
            Some(10) => Some("Lighter-than-air"),
            Some(12) => Some("Ultralight"),
            Some(11 | 14..=20) => return None, // Skydivers, UAVs, spacecraft, surface vehicles and obstacles.
            _ => None,
        };
        let altitude_m = row
            .get(13)
            .and_then(Value::as_f64)
            .or_else(|| row.get(7).and_then(Value::as_f64))
            .map(|m| libm::round(m) as i32);
        Some(Self {
            icao24: address.to_ascii_uppercase(),
            callsign,
            category,
            altitude_m,
            distance,
            expires: seen + POSITION_LIFETIME,
        })
    }
}

fn read_states(bytes: &[u8], center: Location, radius: u8, now: i64) -> Option<Vec<Plane>> {
    let snapshot: Value = serde_json::from_slice(bytes).ok()?;
    match snapshot.get("states")? {
        Value::Null => Some(Vec::new()),
        Value::Array(rows) => Some(
            rows.iter()
                .filter_map(|row| Plane::from_state(row, center, radius, now))
                .collect(),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reads_state_vectors_and_filters_stale_ground_and_outside_positions() {
        let loc = Location {
            lat: 54.6872,
            lon: 25.2797,
        };
        let now = 1_800_000_000;
        let row = json!([
            "abc123",
            "BTI123  ",
            "Latvia",
            now - 3,
            now,
            25.28,
            54.68,
            900,
            false,
            100,
            75,
            2,
            null,
            914.6,
            null,
            false,
            0,
            4
        ]);
        let p = Plane::from_state(&row, loc, 5, now).unwrap();
        assert_eq!(p.identifier(), "BTI123");
        assert_eq!(p.details(), "Large aircraft  |  915 m");
        for (index, value) in [
            (3, json!(now - 40)),
            (3, Value::Null),
            (5, Value::Null),
            (6, json!(55.0)),
            (8, json!(true)),
            (17, json!(16)),
        ] {
            let mut invalid = row.clone();
            invalid[index] = value;
            assert!(Plane::from_state(&invalid, loc, 5, now).is_none());
        }
        let mut basic = row;
        basic.as_array_mut().unwrap().pop();
        basic[1] = Value::Null;
        basic[13] = Value::Null;
        let p = Plane::from_state(&basic, loc, 5, now).unwrap();
        assert_eq!(p.identifier(), "ABC123");
        assert_eq!(p.altitude_m, Some(900));
        let bytes = serde_json::to_vec(&json!({"states":[null,[],basic]})).unwrap();
        assert_eq!(read_states(&bytes, loc, 5, now).unwrap().len(), 1);
        for empty in [br#"{"states":null}"#.as_slice(), br#"{"states":[]}"#] {
            assert!(read_states(empty, loc, 5, now).unwrap().is_empty());
        }
        assert!(read_states(br#"{"error":"offline"}"#, loc, 5, now).is_none());
    }
    #[test]
    fn bounds_enclose_circle_across_date_line_and_at_pole() {
        let loc = Location {
            lat: 0.0,
            lon: 179.99,
        };
        let bounds = loc.bounds(5);
        assert_eq!(bounds.len(), 2);
        assert_eq!(bounds[0].lomax, 180.0);
        assert_eq!(bounds[1].lomin, -180.0);
        assert!(
            bounds
                .iter()
                .all(|b| b.lomin < b.lomax && b.lomax - b.lomin < 0.1)
        );
        let pole = Location {
            lat: 89.99,
            lon: -50.0,
        }
        .bounds(5);
        assert_eq!(
            (pole[0].lomin, pole[0].lomax, pole[0].lamax),
            (-180.0, 180.0, 90.0)
        );
    }
}
