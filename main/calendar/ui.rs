use super::{
    Feed, KEYS, MAX_FEEDS, Nvs, clock_time, download,
    ical::{Agenda, Event, vilnius},
    load_feed, setup,
};
use crate::{
    dashboard::{Widget, dashboard_group, dashboard_label, dashboard_set_visible},
    device::{seconds, spawn, vTaskDelete, with_display},
    face::Face,
    lvgl::*,
    pairing::Session,
    server_settings::button,
    settings::Row,
};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Timelike};
use core::{ffi::c_void, fmt::Write, ptr, sync::atomic::Ordering};

unsafe extern "C" {
    #[cfg(target_os = "none")]
    fn lv_tiny_ttf_create_data(data: *const u8, bytes: usize, pixels: i32) -> Widget;
    #[cfg(target_os = "none")]
    fn lv_obj_set_style_text_font(obj: Widget, font: Widget, selector: u32);
    fn lv_obj_get_screen(obj: Widget) -> Widget;
    fn lv_obj_add_flag(obj: Widget, flags: u32);
    fn lv_label_set_recolor(obj: Widget, enabled: bool);
    fn lv_label_set_long_mode(obj: Widget, mode: u32);
    fn lv_event_get_current_target(event: Widget) -> Widget;
    fn time(out: *mut i64) -> i64;
}
struct Source {
    feed: Feed,
    agenda: Option<(NaiveDate, Agenda)>,
    failed: bool,
    next: i64,
}
impl Source {
    fn today(&self, day: Option<NaiveDate>) -> Option<&Agenda> {
        self.agenda
            .as_ref()
            .filter(|(date, _)| Some(*date) == day)
            .map(|(_, agenda)| agenda)
    }

    fn new(feed: Feed) -> Self {
        Self {
            feed,
            agenda: None,
            failed: false,
            next: 0,
        }
    }
}

pub(crate) struct Calendar {
    settings_subtitle: Widget,
    face: &'static Face,
    dashboard: Widget,
    management: Widget,
    setup_screen: Widget,
    today: Widget,
    row: Widget,
    preview: Widget,
    agenda_label: Widget,
    names: [Widget; MAX_FEEDS],
    remove: [Widget; MAX_FEEDS],
    note: Widget,
    qr: Widget,
    address: Widget,
    session: Option<Arc<Session>>,
    sources: [Option<Source>; MAX_FEEDS],
    day: Option<NaiveDate>,
    minute: Option<NaiveDateTime>,
    online: bool,
    fetching: bool,
    dirty: bool,
}

pub(crate) unsafe fn install(home: Widget, face: &'static Face, entry: Row) -> *mut Calendar {
    unsafe {
        let management = screen();
        let back = button(management, 16, 16, 84, c"Back");
        label(management, 124, 30, 320, "Calendars");
        let names = core::array::from_fn(|i| label(management, 24, 98 + i as i32 * 62, 296, ""));
        let remove =
            core::array::from_fn(|i| button(management, 328, 84 + i as i32 * 62, 128, c"Remove"));
        let add = button(management, 24, 342, 432, c"Add calendar");
        let note = label(management, 24, 407, 432, "");
        let (setup_screen, cancel, qr, address) = crate::pairing::setup_screen("Add calendar");
        let today = screen();
        let done = button(today, 16, 16, 84, c"Back");
        label(today, 128, 30, 310, "Today");
        let scroll = lv_obj_create(today);
        lv_obj_set_pos(scroll, 16, 86);
        lv_obj_set_size(scroll, 448, 378);
        let agenda_label = label(scroll, 0, 0, 394, "");
        let row = dashboard_group(home, 24, 234, 432, 42);
        lv_obj_add_flag(row, 1 << 1); // LV_OBJ_FLAG_CLICKABLE
        let preview = dashboard_label(row, 8, 8, 416, 20, 0xfffaf2, false);
        lv_label_set_recolor(preview, false);
        lv_label_set_long_mode(preview, 1); // dots
        lv_obj_set_size(preview, 416, 26);
        #[cfg(target_os = "none")]
        {
            let data = include_bytes!(env!("MOSAIC_TRANSCRIPT_FONT"));
            let font = lv_tiny_ttf_create_data(data.as_ptr(), data.len(), 20);
            if !font.is_null() {
                for widget in names.into_iter().chain([preview, agenda_label]) {
                    lv_obj_set_style_text_font(widget, font, 0);
                }
            }
        }
        dashboard_set_visible(row, false);
        let nvs = Nvs::open(c"mosaic_calendar", false);
        let sources =
            core::array::from_fn(|i| nvs.as_ref().and_then(|n| load_feed(n, i)).map(Source::new));
        let model = Box::into_raw(Box::new(Calendar {
            settings_subtitle: entry.subtitle,
            face,
            dashboard: lv_obj_get_screen(home),
            management,
            setup_screen,
            today,
            row,
            preview,
            agenda_label,
            names,
            remove,
            note,
            qr,
            address,
            session: None,
            sources,
            day: None,
            minute: None,
            online: false,
            fetching: false,
            dirty: true,
        }));
        (*model).show_feed_count();
        for (target, cb) in [
            (entry.button, manage as Callback),
            (back, home_screen),
            (add, pair),
            (cancel, manage),
            (row, open_today),
            (done, home_screen),
        ] {
            lv_obj_add_event_cb(target, cb, CLICKED, model.cast());
        }
        for target in remove {
            lv_obj_add_event_cb(target, forget, CLICKED, model.cast());
        }
        model
    }
}

fn model(e: Widget) -> *mut Calendar {
    unsafe { lv_event_get_user_data(e).cast() }
}
unsafe extern "C" fn manage(e: Widget) {
    unsafe {
        let ui = model(e);
        if let Some(s) = (*ui).session.take() {
            s.closed.store(true, Ordering::Release);
        }
        (*ui).dirty = true;
        set((*ui).note, "");
        lv_screen_load((*ui).management);
    }
}
unsafe extern "C" fn home_screen(e: Widget) {
    unsafe {
        lv_screen_load((*model(e)).dashboard);
    }
}
unsafe extern "C" fn open_today(e: Widget) {
    unsafe {
        let ui = &mut *model(e);
        // Refresh on opening the agenda so changes since the background sync appear here.
        if ui.online {
            for source in ui.sources.iter_mut().flatten() {
                source.next = 0;
            }
        }
        lv_screen_load(ui.today);
    }
}
unsafe extern "C" fn pair(e: Widget) {
    unsafe {
        let ui = &mut *model(e);
        if ui.sources.iter().all(Option::is_some) {
            set(ui.note, "Remove a calendar to add another.");
            return;
        }
        if !ui.online {
            set(ui.note, "Connect to Wi-Fi first.");
            return;
        }
        let Some(day) = ui.day else {
            set(ui.note, "Waiting for the clock to sync.");
            return;
        };
        let Some(session) = setup::start(ui, day) else {
            set(ui.note, "Setup unavailable. Try again.");
            return;
        };
        let url = session.url.as_bytes();
        lv_qrcode_update(ui.qr, url.as_ptr(), url.len() as u32);
        set(ui.address, &session.url);
        ui.session = Some(session);
        lv_screen_load(ui.setup_screen);
    }
}
unsafe extern "C" fn forget(e: Widget) {
    unsafe {
        let ui = &mut *model(e);
        let target = lv_event_get_current_target(e);
        let Some(i) = ui.remove.iter().position(|&w| w == target) else {
            return;
        };
        if Nvs::open(c"mosaic_calendar", true).is_some_and(|n| n.store::<Feed>(KEYS[i], None)) {
            ui.sources[i] = None;
            ui.show_feed_count();
            ui.dirty = true;
            set(ui.note, "Calendar removed.");
        } else {
            set(ui.note, "Could not save. Try again.");
        }
    }
}

impl Calendar {
    fn show_feed_count(&self) {
        let prompt = "Manage connected calendars";
        let count = self.sources.iter().flatten().count();
        if count == 0 {
            set(self.settings_subtitle, prompt);
        } else {
            set(self.settings_subtitle, &format!("{prompt} ({count})"));
        }
    }

    pub(super) fn connect(
        &mut self,
        f: Feed,
        day: NaiveDate,
        agenda: Agenda,
    ) -> Result<(), &'static str> {
        if unsafe { lv_screen_active() } != self.setup_screen {
            return Err("Setup closed. Start again on Mosaic.");
        }
        let i = self
            .sources
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.feed.url == f.url))
            .or_else(|| self.sources.iter().position(Option::is_none))
            .ok_or("Calendar list is full.")?;
        if !Nvs::open(c"mosaic_calendar", true).is_some_and(|n| n.store(KEYS[i], Some(&f))) {
            return Err("Could not save the calendar. Try again.");
        }
        let mut source = Source::new(f);
        if self.day == Some(day) {
            source.agenda = Some((day, agenda));
            source.next = seconds() + 900;
        }
        self.sources[i] = Some(source);
        self.show_feed_count();
        self.dirty = true;
        Ok(())
    }

    fn render(&self) {
        let mut events: Vec<(&Event, &str)> = Vec::new();
        let mut messages = String::new();
        for (i, source) in self.sources.iter().enumerate() {
            unsafe {
                dashboard_set_visible(self.remove[i], source.is_some());
            }
            let Some(s) = source else {
                set(self.names[i], "");
                continue;
            };
            let agenda = s.today(self.day);
            let status = if !self.online {
                "Offline"
            } else if s.failed {
                "Refresh failed"
            } else if agenda.is_none() {
                "Syncing"
            } else {
                "Connected"
            };
            set(self.names[i], &format!("{}\n{status}", s.feed.name));
            if let Some(a) = agenda {
                events.extend(a.events.iter().map(|e| (e, s.feed.name.as_str())));
                if a.incomplete {
                    let _ = writeln!(messages, "{}: some entries unsupported", s.feed.name);
                }
            }
            if s.failed || agenda.is_none() {
                let _ = writeln!(messages, "{}: {status}", s.feed.name);
            }
        }
        events.sort_by_key(|(e, _)| (!e.all_day, e.start));
        let (preview, mut list) = agenda_text(&events, self.minute, &messages, self.online);
        if events.is_empty()
            && let Some(day) = self.day
        {
            let _ = write!(list, "\n\n{day} · Vilnius");
            for source in self.sources.iter().flatten() {
                if let Some(agenda) = source.today(self.day) {
                    let name = agenda.calendar_name.as_deref().unwrap_or(&source.feed.name);
                    let _ = write!(list, "\n{name}");
                }
            }
        }
        set(self.preview, &preview);
        set(self.agenda_label, &list);
        unsafe {
            dashboard_set_visible(self.row, self.sources.iter().any(Option::is_some));
        }
    }

    pub(crate) fn tick(&mut self, online: bool, clock_ready: bool) {
        let now = seconds();
        let utc = clock_ready
            .then(|| unsafe { time(ptr::null_mut()) })
            .and_then(|t| DateTime::from_timestamp(t, 0))
            .map(|t| t.naive_utc());
        let minute = utc.and_then(|t| t.with_second(0));
        let day = minute.map(|t| vilnius(t).date());
        if self.online != online || self.day != day {
            for s in self.sources.iter_mut().flatten() {
                s.next = 0;
                if self.day != day {
                    s.failed = false;
                }
            }
            self.online = online;
            self.day = day;
            self.dirty = true;
        }
        if let Some(s) = &self.session
            && (!s.active() || !online)
        {
            let saved = s.closed.load(Ordering::Acquire);
            s.closed.store(true, Ordering::Release);
            self.session = None;
            set(
                self.note,
                if saved {
                    "Calendar connected."
                } else {
                    "Setup closed. Tap Add calendar to retry."
                },
            );
            unsafe {
                lv_screen_load(self.management);
            }
        }
        if self.minute != minute || self.dirty {
            self.minute = minute;
            self.dirty = false;
            self.render();
        }
        let cached = self
            .sources
            .iter()
            .flatten()
            .filter_map(|s| s.agenda.as_ref());
        self.face.update_reminder(
            utc,
            cached.flat_map(|(_, a)| a.events.iter().chain(&a.after_midnight)),
        );
        let Some(day) = day.filter(|_| online && !self.fetching) else {
            return;
        };
        if let Some((slot, Some(s))) = self
            .sources
            .iter_mut()
            .enumerate()
            .find(|(_, s)| s.as_ref().is_some_and(|s| now >= s.next))
        {
            s.next = now + 60;
            let feed = s.feed.clone();
            self.fetching = spawn(
                c"calendar",
                Fetch {
                    feed,
                    slot,
                    day,
                    ui: self,
                },
                fetch,
            );
            if !self.fetching {
                self.sources[slot].as_mut().unwrap().failed = true;
                self.dirty = true;
            }
        }
    }
}

fn agenda_text(
    events: &[(&Event, &str)],
    now: Option<NaiveDateTime>,
    messages: &str,
    online: bool,
) -> (String, String) {
    let mut list = String::new();
    if !online {
        list.push_str("Offline · Last sync\n\n");
    }
    list.push_str(messages);
    if !messages.is_empty() {
        list.push('\n');
    }
    for (e, name) in events {
        let when = if e.all_day {
            "All day".to_string()
        } else if now.is_some_and(|t| vilnius(e.start).date() < vilnius(t).date()) {
            "Continues today".to_string()
        } else {
            clock_time(e.start)
        };
        let _ = write!(list, "{when}  ·  {name}\n{}\n\n", e.title);
    }
    if events.is_empty() && messages.is_empty() {
        list.push_str("No events today");
    }
    let next = now.and_then(|now| {
        events
            .iter()
            .find(|(e, _)| !e.all_day && (e.end > now || e.start >= now))
            .map(|(e, _)| {
                let when = if e.start < now {
                    "Now".to_string()
                } else {
                    clock_time(e.start)
                };
                format!("{when}  ·  {}", e.title)
            })
    });
    let preview = next
        .or_else(|| {
            events
                .iter()
                .find(|(e, _)| e.all_day)
                .map(|(e, _)| format!("All day  ·  {}", e.title))
        })
        .unwrap_or_else(|| {
            if !messages.is_empty() {
                "Today  ·  Calendar status"
            } else if events.is_empty() {
                "Today  ·  No events"
            } else {
                "Today  ·  No more events"
            }
            .to_string()
        });
    (preview, list.trim_end().to_string())
}

struct Fetch {
    feed: Feed,
    slot: usize,
    day: NaiveDate,
    ui: *mut Calendar,
}
extern "C" fn fetch(arg: *mut c_void) {
    let job = unsafe { Box::from_raw(arg.cast::<Fetch>()) };
    let result = download(&job.feed, job.day);
    unsafe {
        with_display(job.ui, |ui| {
            ui.fetching = false;
            ui.dirty = true;
            if ui.day != Some(job.day) {
                return;
            }
            let Some(s) = &mut ui.sources[job.slot] else {
                return;
            };
            if s.feed.url != job.feed.url {
                return;
            }
            s.failed = result.is_err();
            if let Ok(a) = result {
                s.agenda = Some((job.day, a));
            }
            s.next = if ui.online {
                seconds() + if s.failed { 60 } else { 900 }
            } else {
                0
            };
        });
    }
    drop(job);
    unsafe { vTaskDelete(ptr::null_mut()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dashboard_advances_from_current_to_next_and_keeps_full_agenda() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();
        let at = |h| day.and_hms_opt(h, 0, 0).unwrap();
        let event = |name: &str, a, b, all_day| Event {
            uid: None,
            title: name.into(),
            start: at(a),
            end: at(b),
            all_day,
        };
        let all = event("Birthday", 0, 23, true);
        let first = event("Planning", 7, 9, false);
        let next = event("Lunch", 11, 12, false);
        let events = [(&all, "Family"), (&first, "Work"), (&next, "Personal")];
        for (hour, preview) in [
            (6, "09:00  ·  Planning"),
            (8, "Now  ·  Planning"),
            (9, "13:00  ·  Lunch"),
            (12, "All day  ·  Birthday"),
        ] {
            let (shown, list) = agenda_text(&events, Some(at(hour)), "", true);
            assert_eq!(shown, preview);
            assert!(list.starts_with("All day"));
            assert!(list.contains("Planning") && list.contains("Personal"));
        }
    }
}
