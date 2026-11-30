mod ical;
mod recurrence;
mod setup;
pub(super) mod ui;

use alloc::{
    ffi::CString,
    string::{String, ToString},
    vec::Vec,
};
use chrono::NaiveDate;
use core::ffi::{c_char, c_int};
use serde::{Deserialize, Serialize};

const MAX_FEEDS: usize = 4;
const MAX_FEED_BYTES: usize = 2 * 1024 * 1024;
const KEYS: [&core::ffi::CStr; MAX_FEEDS] = [c"feed0", c"feed1", c"feed2", c"feed3"];
const INVALID_ADDRESS: &str = "Copy the full Google Calendar address labeled Secret address in iCal format or Public address in iCal format. It ends in /basic.ics.";

#[derive(Clone, Serialize, Deserialize)]
struct Feed {
    name: String,
    url: String,
}
impl Feed {
    fn new(name: &str, url: &str) -> Result<Self, &'static str> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 24 || name.chars().any(char::is_control) {
            return Err("Enter a calendar name between 1 and 24 characters.");
        }
        let url = url.trim();
        if url.len() > 768 {
            return Err(INVALID_ADDRESS);
        }
        let tail = url
            .strip_prefix("https://calendar.google.com/calendar/ical/")
            .or_else(|| url.strip_prefix("https://www.google.com/calendar/ical/"))
            .ok_or(INVALID_ADDRESS)?;
        let mut parts = tail.split('/');
        let id = parts.next().ok_or(INVALID_ADDRESS)?;
        let access = parts.next().ok_or(INVALID_ADDRESS)?;
        let private = access.strip_prefix("private-").is_some_and(|key| {
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"@._%+-~".contains(&b))
            || (!private && access != "public")
            || parts.next() != Some("basic.ics")
            || parts.next().is_some()
        {
            return Err(INVALID_ADDRESS);
        }
        Ok(Self {
            name: name.to_string(),
            url: alloc::format!("https://calendar.google.com/calendar/ical/{tail}"),
        })
    }
}

unsafe extern "C" {
    fn dashboard_https_get(url: *const c_char, dst: *mut u8, capacity: c_int) -> c_int;
}

use crate::device::Nvs;

fn load_feed(nvs: &Nvs, slot: usize) -> Option<Feed> {
    let mut buf = [0u8; 1024];
    let f: Feed = serde_json::from_slice(nvs.read(KEYS[slot], &mut buf)?).ok()?;
    Feed::new(&f.name, &f.url).ok()
}

fn download(feed: &Feed, day: NaiveDate) -> Result<ical::Agenda, &'static str> {
    let url = CString::new(feed.url.as_bytes()).map_err(|_| "Invalid feed address.")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(MAX_FEED_BYTES)
        .map_err(|_| "Not enough memory. Try again.")?;
    bytes.resize(MAX_FEED_BYTES, 0);
    let n = unsafe { dashboard_https_get(url.as_ptr(), bytes.as_mut_ptr(), bytes.len() as i32) };
    if n <= 0 {
        if feed.url.ends_with("/public/basic.ics") {
            return Err(
                "Could not download this public feed. Google only serves it when the calendar is shared publicly. For a private calendar, paste its Secret address in iCal format. If it is already public, check Wi-Fi and the 2 MiB feed limit.",
            );
        }
        return Err("Could not read feed. Check the secret link, Wi-Fi and 2 MiB limit.");
    }
    ical::parse(&mut bytes[..n as usize], day).ok_or("Google did not return a complete calendar.")
}
