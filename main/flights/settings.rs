use super::{Location, NEARBY_INTERVAL_SECS, QUIET_INTERVAL_SECS};
use crate::{device::Nvs, pairing};
use alloc::{
    format,
    string::{String, ToString},
};
use core::fmt::Write;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Config {
    pub enabled: bool,
    pub location: Location,
    pub radius: u8,
}

#[derive(PartialEq, Eq, Debug)]
pub(super) enum Action {
    Preview,
    Save,
}

impl Config {
    fn validate(&self) -> Result<(), &'static str> {
        if !self.location.valid() {
            return Err("Latitude must be between -90 and 90 and longitude between -180 and 180.");
        }
        if !(1..=25).contains(&self.radius) {
            return Err("Choose a radius between 1 and 25 km.");
        }
        Ok(())
    }
    pub fn load() -> Option<Self> {
        // Retain settings on upgrade and discard the previous provider's token.
        let mut buf = [0; 1024];
        let mut saved: serde_json::Value =
            serde_json::from_slice(Nvs::open(c"mosaic_flights", false)?.read(c"config", &mut buf)?)
                .ok()?;
        let had_token = saved.as_object_mut()?.remove("token").is_some();
        let config: Self = serde_json::from_value(saved).ok()?;
        config.validate().ok()?;
        if had_token {
            // The old token is ignored even if the one-time rewrite must retry next boot.
            let _ = config.save();
        }
        Some(config)
    }
    pub fn save(&self) -> Result<(), &'static str> {
        self.validate()?;
        Nvs::open(c"mosaic_flights", true)
            .is_some_and(|n| n.store(c"config", Some(self)))
            .then_some(())
            .ok_or("Could not save flight settings. Try again.")
    }
    pub fn from_form(bytes: &[u8], saved: Option<&Self>) -> Result<(Self, Action), &'static str> {
        let (mut lat, mut lon, mut radius) = (None, None, None);
        let mut action = Action::Save;
        for field in core::str::from_utf8(bytes)
            .map_err(|_| "Invalid form.")?
            .split('&')
        {
            let (key, raw) = field.split_once('=').ok_or("Invalid form.")?;
            let value = pairing::decode(raw).ok_or("Invalid form.")?;
            match key {
                "lat" => lat = value.trim().parse().ok(),
                "lon" => lon = value.trim().parse().ok(),
                "radius" => radius = value.parse().ok(),
                "action" if value == "preview" => action = Action::Preview,
                "action" if value == "save" => action = Action::Save,
                _ => return Err("Invalid form."),
            }
        }
        let config = Self {
            enabled: saved.is_some_and(|s| s.enabled),
            location: Location {
                lat: lat.ok_or("Enter latitude in decimal degrees.")?,
                lon: lon.ok_or("Enter longitude in decimal degrees.")?,
            },
            radius: radius.ok_or("Enter a whole number of kilometres.")?,
        };
        config.validate()?;
        Ok((config, action))
    }
}

pub(super) fn page(config: Option<&Config>) -> String {
    let lat = config
        .map(|s| s.location.lat.to_string())
        .unwrap_or_default();
    let lon = config
        .map(|s| s.location.lon.to_string())
        .unwrap_or_default();
    let radius = config.map_or(5, |s| s.radius);
    let mut bounds = String::new();
    if let Some(c) = config {
        let boxes = c.location.bounds(c.radius);
        let _ = write!(
            bounds,
            "<h2>Suggested OpenSky bounds</h2><p>For {:.4}, {:.4} within {} km.</p>",
            c.location.lat, c.location.lon, c.radius
        );
        if boxes.len() == 2 {
            bounds
                .push_str("<p>This area crosses the date line and uses two search rectangles.</p>");
        }
        for b in boxes {
            let _ = write!(
                bounds,
                "<table><tr><th>lamin</th><td>{:.4}</td><th>lomin</th><td>{:.4}</td></tr><tr><th>lamax</th><td>{:.4}</td><th>lomax</th><td>{:.4}</td></tr></table>",
                b.lamin, b.lomin, b.lamax, b.lomax
            );
        }
    }
    format!(
        r#"<!doctype html><html lang="en"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Nearby planes on Mosaic</title>
<style>body{{font:18px system-ui;max-width:28rem;margin:2rem auto;padding:0 1rem}}label,input{{display:block}}input,button{{font:inherit;padding:.6rem;box-sizing:border-box}}input{{width:100%;margin:.3rem 0 1rem}}table{{font-variant-numeric:tabular-nums;margin-bottom:.6rem}}th,td{{text-align:left;padding:.2rem .4rem}}</style>
<h1>Nearby planes</h1><form method="post">
<label>Latitude<input name="lat" type="number" step="any" min="-90" max="90" value="{lat}" required></label>
<label>Longitude<input name="lon" type="number" step="any" min="-180" max="180" value="{lon}" required></label>
<label>Radius (km)<input name="radius" type="number" min="1" max="25" value="{radius}" required></label>
<button name="action" value="preview">Preview bounds</button> <button name="action" value="save">Save settings</button></form>
{bounds}<p>Mosaic checks OpenSky every {QUIET_INTERVAL_SECS} seconds when quiet and every {NEARBY_INTERVAL_SECS} seconds with planes nearby. Anonymous access shares 400 daily credits per IP address.</p>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_and_request_use_the_same_vilnius_bounds() {
        let (c, action) =
            Config::from_form(b"lat=54.6872&lon=25.2797&radius=5&action=preview", None).unwrap();
        assert_eq!(action, Action::Preview);
        assert!(!c.enabled);
        let bounds = c.location.bounds(c.radius);
        let b = &bounds[0];
        let page = page(Some(&c));
        for (key, value) in [
            ("lamin", b.lamin),
            ("lomin", b.lomin),
            ("lamax", b.lamax),
            ("lomax", b.lomax),
        ] {
            assert!(page.contains(&format!("<th>{key}</th><td>{value:.4}</td>")));
            assert!(b.to_string().contains(&format!("{key}={value:.4}")));
        }
        assert!(
            b.lamin < c.location.lat
                && b.lamax > c.location.lat
                && b.lomin < c.location.lon
                && b.lomax > c.location.lon
        );
        for v in ["NaN", "91", "-inf", ""] {
            assert!(
                Config::from_form(format!("lat={v}&lon=25&radius=3").as_bytes(), Some(&c)).is_err()
            );
        }
        assert_eq!(
            Config::from_form(b"lat=0&lon=0&radius=5&action=save", Some(&c))
                .unwrap()
                .1,
            Action::Save
        );
    }
}
