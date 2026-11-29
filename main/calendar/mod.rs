mod ical;
mod recurrence;
mod setup;
pub(super) mod ui;

use alloc::{
    boxed::Box,
    ffi::CString,
    string::{String, ToString},
    vec::Vec,
};
use chrono::NaiveDate;
use core::{
    ffi::{c_char, c_int, c_void},
    ptr,
};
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
    fn nvs_open(ns: *const c_char, mode: c_int, out: *mut u32) -> c_int;
    fn nvs_close(handle: u32);
    fn nvs_commit(handle: u32) -> c_int;
    fn nvs_get_blob(handle: u32, key: *const c_char, buf: *mut c_void, len: *mut usize) -> c_int;
    fn nvs_set_blob(handle: u32, key: *const c_char, buf: *const c_void, len: usize) -> c_int;
    fn nvs_erase_key(handle: u32, key: *const c_char) -> c_int;
    fn dashboard_https_get(url: *const c_char, dst: *mut u8, capacity: c_int) -> c_int;
    fn xTaskCreatePinnedToCore(
        task: extern "C" fn(*mut c_void),
        name: *const c_char,
        stack_bytes: u32,
        arg: *mut c_void,
        priority: u32,
        handle: *mut *mut c_void,
        core: c_int,
    ) -> c_int;
    fn vTaskDelete(task: *mut c_void);
    fn bsp_display_lock(timeout_ms: i32) -> bool;
    fn bsp_display_unlock();
    fn esp_timer_get_time() -> i64;
}

struct Nvs(u32);
impl Nvs {
    fn open(write: bool) -> Option<Self> {
        let mut h = 0;
        (unsafe { nvs_open(c"mosaic_calendar".as_ptr(), i32::from(write), &mut h) } == 0)
            .then_some(h)
            .map(Self)
    }
    fn load(&self, slot: usize) -> Option<Feed> {
        let mut buf = [0u8; 1024];
        let mut len = buf.len();
        if unsafe {
            nvs_get_blob(
                self.0,
                KEYS[slot].as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        } != 0
        {
            return None;
        }
        let f: Feed = serde_json::from_slice(buf.get(..len)?).ok()?;
        Feed::new(&f.name, &f.url).ok()
    }
    fn store(&self, slot: usize, feed: Option<&Feed>) -> bool {
        let key = KEYS[slot].as_ptr();
        let result = if let Some(f) = feed {
            let Ok(bytes) = serde_json::to_vec(f) else {
                return false;
            };
            unsafe { nvs_set_blob(self.0, key, bytes.as_ptr().cast(), bytes.len()) }
        } else {
            unsafe { nvs_erase_key(self.0, key) }
        };
        result == 0 && unsafe { nvs_commit(self.0) } == 0
    }
}
impl Drop for Nvs {
    fn drop(&mut self) {
        unsafe { nvs_close(self.0) }
    }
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

fn seconds() -> i64 {
    (unsafe { esp_timer_get_time() }) / 1_000_000
}
fn spawn<T>(task: T, entry: extern "C" fn(*mut c_void)) -> bool {
    let arg = Box::into_raw(Box::new(task));
    if unsafe {
        xTaskCreatePinnedToCore(
            entry,
            c"calendar".as_ptr(),
            16384,
            arg.cast(),
            3,
            ptr::null_mut(),
            i32::MAX,
        )
    } != 1
    {
        unsafe { drop(Box::from_raw(arg)) };
        return false;
    }
    true
}
