use super::{
    Feed, MAX_FEEDS, Nvs, bsp_display_lock, bsp_display_unlock, download,
    ical::{Agenda, Event, vilnius},
    seconds, setup, spawn, vTaskDelete,
};
use crate::{
    dashboard::{Widget, dashboard_group, dashboard_label, dashboard_set_visible},
    lvgl::*,
    server_settings::button,
};
use alloc::{
    boxed::Box,
    ffi::CString,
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
    fn lv_obj_get_parent(obj: Widget) -> Widget;
    fn lv_obj_get_child(obj: Widget, index: i32) -> Widget;
    fn lv_obj_get_screen(obj: Widget) -> Widget;
    fn lv_obj_add_flag(obj: Widget, flags: u32);
    fn lv_label_set_recolor(obj: Widget, enabled: bool);
    fn lv_label_set_long_mode(obj: Widget, mode: u32);
    fn lv_qrcode_create(parent: Widget) -> Widget;
    fn lv_qrcode_set_size(obj: Widget, size: i32);
    fn lv_qrcode_set_quiet_zone(obj: Widget, enabled: bool);
    fn lv_qrcode_update(obj: Widget, data: *const u8, len: u32) -> u32;
    fn lv_event_get_current_target(event: Widget) -> Widget;
    fn time(out: *mut i64) -> i64;
}
struct Source {
    feed: Feed,
    agenda: Option<Agenda>,
    failed: bool,
    next: i64,
}
impl Source {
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
    session: Option<Arc<setup::Session>>,
    sources: [Option<Source>; MAX_FEEDS],
    day: Option<NaiveDate>,
    minute: Option<NaiveDateTime>,
    online: bool,
    fetching: bool,
    dirty: bool,
}

fn label(parent: Widget, x: i32, y: i32, w: i32, value: &str) -> Widget {
    unsafe {
        let l = lv_label_create(parent);
        lv_obj_set_pos(l, x, y);
        lv_obj_set_width(l, w);
        set(l, value);
        l
    }
}
fn set(widget: Widget, s: &str) {
    // All external names and event titles have been stripped of control characters.
    if let Ok(s) = CString::new(s) {
        unsafe {
            lv_label_set_text(widget, s.as_ptr());
        }
    }
}
fn screen() -> Widget {
    unsafe {
        let s = lv_obj_create(ptr::null_mut());
        lv_obj_remove_flag(s, SCROLLABLE);
        s
    }
}

pub(crate) unsafe fn install(home: Widget) -> *mut Calendar {
    unsafe {
        let settings = lv_obj_get_child(lv_obj_get_parent(home), 1);
        let entry = button(settings, 24, 256, 432, c"Calendar");
        let management = screen();
        let back = button(management, 16, 16, 84, c"Back");
        label(management, 124, 30, 320, "Calendars");
        let names = core::array::from_fn(|i| label(management, 24, 98 + i as i32 * 62, 296, ""));
        let remove =
            core::array::from_fn(|i| button(management, 328, 84 + i as i32 * 62, 128, c"Remove"));
        let add = button(management, 24, 342, 432, c"Add calendar");
        let note = label(management, 24, 407, 432, "");
        let setup_screen = screen();
        let cancel = button(setup_screen, 16, 16, 94, c"Back");
        label(setup_screen, 126, 30, 335, "Add calendar");
        let qr = lv_qrcode_create(setup_screen);
        lv_qrcode_set_size(qr, 224);
        lv_qrcode_set_quiet_zone(qr, true);
        lv_obj_set_pos(qr, 128, 85);
        label(
            setup_screen,
            24,
            324,
            432,
            "Scan or open this address on the same Wi-Fi.",
        );
        let address = label(setup_screen, 24, 393, 432, "");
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
        let nvs = Nvs::open(false);
        let sources =
            core::array::from_fn(|i| nvs.as_ref().and_then(|n| n.load(i)).map(Source::new));
        let model = Box::into_raw(Box::new(Calendar {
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
        for (target, cb) in [
            (entry, manage as Callback),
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

// Mutations, whether from LVGL callbacks or task completions, are serialized by
// the display lock. Workers hold only a raw pointer to this lifetime-long model.
pub(super) unsafe fn with_display<T>(
    ui: *mut Calendar,
    f: impl FnOnce(&mut Calendar) -> T,
) -> Option<T> {
    if !unsafe { bsp_display_lock(-1) } {
        return None;
    }
    let out = f(unsafe { &mut *ui });
    unsafe { bsp_display_unlock() };
    Some(out)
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
        lv_screen_load((*model(e)).today);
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
        if Nvs::open(true).is_some_and(|n| n.store(i, None)) {
            ui.sources[i] = None;
            ui.dirty = true;
            set(ui.note, "Calendar removed.");
        } else {
            set(ui.note, "Could not save. Try again.");
        }
    }
}

fn clock_time(t: NaiveDateTime) -> String {
    let t = vilnius(t);
    format!("{:02}:{:02}", t.hour(), t.minute())
}

impl Calendar {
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
        if !Nvs::open(true).is_some_and(|n| n.store(i, Some(&f))) {
            return Err("Could not save the calendar. Try again.");
        }
        let mut source = Source::new(f);
        if self.day == Some(day) {
            source.agenda = Some(agenda);
            source.next = seconds() + 900;
        }
        self.sources[i] = Some(source);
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
            let status = if !self.online {
                "Offline"
            } else if s.failed {
                "Refresh failed"
            } else if s.agenda.is_none() {
                "Syncing"
            } else {
                "Connected"
            };
            set(self.names[i], &format!("{}\n{status}", s.feed.name));
            if let Some(a) = &s.agenda {
                events.extend(a.events.iter().map(|e| (e, s.feed.name.as_str())));
                if a.incomplete {
                    let _ = writeln!(messages, "{}: some entries unsupported", s.feed.name);
                }
            }
            if s.failed || s.agenda.is_none() {
                let _ = writeln!(messages, "{}: {status}", s.feed.name);
            }
        }
        events.sort_by_key(|(e, _)| (!e.all_day, e.start));
        let (preview, list) = agenda_text(&events, self.minute, &messages, self.online);
        set(self.preview, &preview);
        set(self.agenda_label, &list);
        unsafe {
            dashboard_set_visible(self.row, self.sources.iter().any(Option::is_some));
        }
    }

    pub(crate) fn tick(&mut self, online: bool, clock_ready: bool) {
        let now = seconds();
        let minute = clock_ready
            .then(|| unsafe { time(ptr::null_mut()) })
            .and_then(|t| DateTime::from_timestamp(t.div_euclid(60) * 60, 0))
            .map(|t| t.naive_utc());
        let day = minute.map(|t| vilnius(t).date());
        if self.online != online || self.day != day {
            for s in self.sources.iter_mut().flatten() {
                s.next = 0;
                if self.day != day {
                    s.agenda = None;
                    s.failed = false;
                }
            }
            self.online = online;
            self.day = day;
            self.dirty = true;
        }
        if let Some(s) = &self.session
            && (s.closed.load(Ordering::Acquire) || now >= s.expires || !online)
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
                s.agenda = Some(a);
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
