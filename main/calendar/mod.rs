mod ical;
mod recurrence;
mod setup;
pub(super) mod ui;

use alloc::{
    ffi::CString,
    string::{String, ToString},
    vec::Vec,
};
use chrono::{Duration, NaiveDate, NaiveDateTime, Timelike};
use core::ffi::{c_char, c_int};
use serde::{Deserialize, Serialize};

pub(crate) use ical::Event;
const REMINDER_LEAD: Duration = Duration::minutes(5);

pub(crate) fn clock_time(utc: NaiveDateTime) -> String {
    let t = ical::vilnius(utc);
    alloc::format!("{:02}:{:02}", t.hour(), t.minute())
}

impl Event {
    fn same_occurrence(&self, other: &Self) -> bool {
        self.start == other.start
            && match (&self.uid, &other.uid) {
                (Some(a), Some(b)) => a == b,
                (None, None) => self.title == other.title,
                _ => false,
            }
    }
}

#[derive(Default)]
pub(crate) struct Reminders {
    pub current: Option<(Event, i64)>,
    opened: Vec<Event>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReminderChange {
    Unchanged,
    New,
    Updated,
}

impl Reminders {
    pub fn update<'a>(
        &mut self,
        now: Option<NaiveDateTime>,
        events: impl Iterator<Item = &'a Event>,
    ) -> ReminderChange {
        let next = now.and_then(|now| {
            self.opened.retain(|e| e.start > now);
            events
                .filter(|e| !e.all_day && e.start > now && e.start - now <= REMINDER_LEAD)
                .filter(|e| !self.opened.iter().any(|seen| seen.same_occurrence(e)))
                .min_by_key(|e| e.start)
                .map(|e| (e, ((e.start - now).num_seconds() + 59) / 60))
        });
        let change = match (&self.current, next) {
            (None, None) => return ReminderChange::Unchanged,
            (Some((old, minutes)), Some((e, m))) if old.same_occurrence(e) => {
                if *minutes == m && old.title == e.title {
                    return ReminderChange::Unchanged;
                }
                ReminderChange::Updated
            }
            (_, Some(_)) => ReminderChange::New,
            (_, None) => ReminderChange::Updated,
        };
        self.current = next.map(|(e, m)| (e.clone(), m));
        change
    }

    pub fn open(&mut self) -> Option<&Event> {
        let (event, _) = self.current.take()?;
        self.opened.push(event);
        self.opened.last()
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use ReminderChange::*;

    #[test]
    fn countdown_tracks_the_next_timed_start_to_the_second() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let start = day.and_hms_opt(8, 0, 15).unwrap();
        let meeting = Event {
            uid: Some("team".into()),
            title: "Standup".into(),
            start,
            end: start + Duration::minutes(15),
            all_day: false,
        };
        let all_day = Event {
            all_day: true,
            ..meeting.clone()
        };
        let ongoing = Event {
            start: start - Duration::hours(1),
            ..meeting.clone()
        };
        let mut state = Reminders::default();
        for (seconds_before, change, minutes) in [
            (301, Unchanged, None),
            (300, New, Some(5)),
            (241, Unchanged, Some(5)),
            (240, Updated, Some(4)),
            (1, Updated, Some(1)),
            (0, Updated, None),
        ] {
            let now = start - Duration::seconds(seconds_before);
            assert_eq!(
                state.update(Some(now), [&all_day, &ongoing, &meeting].into_iter()),
                change
            );
            assert_eq!(state.current.as_ref().map(|(_, m)| *m), minutes);
        }
    }

    #[test]
    fn opening_survives_refresh_and_allows_overlapping_and_rescheduled_events() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let now = day.and_hms_opt(21, 58, 0).unwrap();
        let at = Some(now);
        let first = Event {
            uid: Some("team".into()),
            title: "Standup".into(),
            start: now + Duration::minutes(2),
            end: now + Duration::minutes(20),
            all_day: false,
        };
        let next = Event {
            uid: Some("other".into()),
            start: first.start + Duration::minutes(1),
            ..first.clone()
        };
        let mut state = Reminders::default();
        assert_eq!(state.update(at, [&next, &first].into_iter()), New);
        assert_eq!(clock_time(state.open().unwrap().start), "00:00");
        let renamed = Event {
            title: "Daily".into(),
            ..first.clone()
        };
        assert_eq!(state.update(at, [&renamed, &first].into_iter()), Unchanged);
        assert_eq!(state.update(at, [&renamed, &next].into_iter()), New);
        assert_eq!(state.open().unwrap().uid, next.uid);
        let moved = Event {
            start: next.start,
            ..renamed
        };
        assert_eq!(state.update(at, [&next, &moved].into_iter()), New);
        assert_eq!(state.update(at, core::iter::empty()), Updated); // removed on refresh
        assert_eq!(state.update(None, [&moved].into_iter()), Unchanged);
    }
}
