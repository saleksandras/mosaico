use crate::{
    lvgl::{self, Callback},
    weather::{self, Forecast, Symbol},
};
use alloc::{boxed::Box, ffi::CString, format, vec};
use core::ffi::{CStr, c_char, c_int, c_void};

pub(crate) type Widget = *mut c_void;
const BACKGROUND: u32 = 0x000000;
const CREAM: u32 = 0xfffaf2;
const CORAL: u32 = 0xe25a42;
const MUTED: u32 = 0xcbbcaf;
const REFRESH_SECS: i64 = 15 * 60;
const MAX_AGE_SECS: i64 = 30 * 60;
const RETRY_SECS: i64 = 60;
const SWIPE_HINT_MS: u32 = 10_000;

#[repr(C)]
#[derive(Default, PartialEq, Eq, Clone, Copy)]
struct Clock {
    date: i32,
    weekday: i32,
    hour: i32,
    minute: i32,
}

unsafe extern "C" {
    fn lv_obj_get_screen(obj: Widget) -> Widget;
    fn lv_obj_get_parent(obj: Widget) -> Widget;
    fn lv_tileview_get_tile_active(tileview: Widget) -> Widget;
    fn lv_event_get_code(event: Widget) -> u32;
    fn lv_obj_remove_event_cb(obj: Widget, callback: Callback) -> u32;
    fn lv_obj_delete_delayed(obj: Widget, delay_ms: u32);
    fn nvs_open(namespace: *const c_char, mode: c_int, handle: *mut u32) -> c_int;
    fn nvs_get_u8(handle: u32, key: *const c_char, value: *mut u8) -> c_int;
    fn nvs_set_u8(handle: u32, key: *const c_char, value: u8) -> c_int;
    fn nvs_commit(handle: u32) -> c_int;
    fn nvs_close(handle: u32);
    pub(crate) fn dashboard_style_home(tile: Widget, background: u32, foreground: u32);
    fn dashboard_load_fonts(data: *const u8, len: usize);
    pub(crate) fn dashboard_group(
        parent: Widget,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Widget;
    pub(crate) fn dashboard_label(
        parent: Widget,
        x: i32,
        y: i32,
        width: i32,
        size: i32,
        color: u32,
        right: bool,
    ) -> Widget;
    fn dashboard_weather_icon(parent: Widget, x: i32, y: i32) -> Widget;
    fn dashboard_set_symbol(icon: Widget, symbol: u32);
    pub(crate) fn dashboard_set_visible(obj: Widget, visible: bool);
    fn lv_label_set_text(obj: Widget, text: *const c_char);
    fn dashboard_clock_read(out: *mut Clock) -> bool;
    fn dashboard_start_fetch(model: *mut c_void) -> bool;
    fn dashboard_https_get(url: *const c_char, dst: *mut u8, capacity: c_int) -> c_int;
    fn wifi_station_is_connected() -> bool;
    fn esp_timer_get_time() -> i64;
    fn bsp_display_lock(timeout_ms: i32) -> bool;
    fn bsp_display_unlock();
    fn setenv(key: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn tzset();
    pub(crate) fn dashboard_round_rect(
        layer: Widget,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: u32,
    );
    pub(crate) fn dashboard_stroke(
        layer: Widget,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        w: i32,
        color: u32,
    );
}

fn text(label: Widget, value: &CStr) {
    // LVGL copies the string before returning. Called only under the display lock.
    unsafe { lv_label_set_text(label, value.as_ptr()) }
}

fn first_dashboard_visit() -> bool {
    let key = c"swipe_hint_seen".as_ptr();
    let mut handle = 0;
    let mut seen = 0;
    unsafe {
        if nvs_open(c"mosaic_ui".as_ptr(), 1, &mut handle) != 0 {
            return true;
        }
        let first = nvs_get_u8(handle, key, &mut seen) != 0 || seen == 0;
        if first && nvs_set_u8(handle, key, 1) == 0 {
            nvs_commit(handle);
        }
        nvs_close(handle);
        first
    }
}

unsafe extern "C" fn show_swipe_hint(event: Widget) {
    unsafe {
        let tile = lvgl::lv_event_get_user_data(event);
        let screen = lv_obj_get_screen(tile);
        lv_obj_remove_event_cb(screen, show_swipe_hint);
        if !first_dashboard_visit() {
            return;
        }
        let hint = dashboard_label(tile, 180, 438, 268, 14, MUTED, true);
        text(hint, c"Swipe up for Settings or down for face");
        lvgl::lv_obj_add_event_cb(screen, hide_swipe_hint, lvgl::SCREEN_UNLOAD_START, hint);
        lvgl::lv_obj_add_event_cb(
            lv_obj_get_parent(tile),
            hide_swipe_hint,
            lvgl::VALUE_CHANGED,
            hint,
        );
        lvgl::lv_obj_add_event_cb(hint, detach_swipe_hint, lvgl::DELETE, tile);
        lv_obj_delete_delayed(hint, SWIPE_HINT_MS);
    }
}

unsafe extern "C" fn hide_swipe_hint(event: Widget) {
    unsafe {
        let hint = lvgl::lv_event_get_user_data(event);
        if lv_event_get_code(event) == lvgl::VALUE_CHANGED {
            let tile = lv_obj_get_parent(hint);
            if lv_tileview_get_tile_active(lv_obj_get_parent(tile)) == tile {
                return;
            }
        }
        dashboard_set_visible(hint, false);
    }
}

unsafe extern "C" fn detach_swipe_hint(event: Widget) {
    unsafe {
        let tile = lvgl::lv_event_get_user_data(event);
        lv_obj_remove_event_cb(lv_obj_get_screen(tile), hide_swipe_hint);
        lv_obj_remove_event_cb(lv_obj_get_parent(tile), hide_swipe_hint);
    }
}

struct Home {
    usage: crate::settings::usage::Page,
    wifi: crate::settings::WifiSummary,
    key_setup: &'static crate::server_settings::KeySetup,
    flights: *mut crate::flights::ui::Flights,
    calendar: *mut crate::calendar::ui::Calendar,
    date: Widget,
    clock: Widget,
    panel: Widget,
    icon: Widget,
    temperature: Widget,
    condition: Widget,
    range: Widget,
    last_clock: Option<Clock>,
    shown: Option<Forecast>,
    fetched_at: i64,
    next_fetch: i64,
    fetching: bool,
    discard_fetch: bool,
}

fn now_seconds() -> i64 {
    unsafe { esp_timer_get_time() / 1_000_000 }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mosaic_home_create(
    tile: Widget,
    settings_tile: Widget,
    open_wifi: Callback,
) -> *mut Home {
    static DIGITS: &[u8] = include_bytes!("fonts/clock-digits.ttf");
    unsafe {
        lvgl::align_display_updates(tile);
        setenv(c"TZ".as_ptr(), weather::LOCAL_TZ.as_ptr(), 1);
        tzset();
        dashboard_style_home(tile, BACKGROUND, CREAM);
        dashboard_load_fonts(DIGITS.as_ptr(), DIGITS.len());
        let date = dashboard_label(tile, 30, 40, 365, 32, CREAM, false);
        let clock = dashboard_label(tile, 24, 72, 442, 162, CREAM, false);
        text(date, c"Waiting for time");
        text(clock, c"--#e25a42 :--#");
        let panel = dashboard_group(tile, 0, 277, 480, 188);
        dashboard_set_visible(panel, false);
        let icon = dashboard_weather_icon(panel, 32, 0);
        let condition = dashboard_label(panel, 32, 76, 226, 20, CORAL, false);
        let range = dashboard_label(panel, 32, 108, 226, 20, CREAM, false);
        let temperature = dashboard_label(panel, 255, 0, 193, 82, CREAM, true);
        let location = dashboard_label(panel, 245, 89, 203, 20, CREAM, true);
        let location_text = CString::new(format!("Outdoor • {}", weather::CITY)).unwrap();
        text(location, &location_text);
        let credit = dashboard_label(panel, 32, 161, 180, 14, MUTED, false);
        text(credit, c"Open-Meteo");
        let entries = crate::settings::install(settings_tile, open_wifi);
        let key_setup = crate::server_settings::install(
            entries.transcription,
            entries.api_key,
            lv_obj_get_screen(tile),
        );
        let face = crate::face::install(tile);
        let calendar = crate::calendar::ui::install(tile, face, entries.calendar);
        let flights = crate::flights::ui::install(tile, face.flight_slot, entries.planes);
        lvgl::lv_obj_add_event_cb(
            lv_obj_get_screen(tile),
            show_swipe_hint,
            lvgl::SCREEN_LOADED,
            tile,
        );
        Box::into_raw(Box::new(Home {
            usage: entries.usage,
            wifi: entries.wifi,
            key_setup,
            calendar,
            flights,
            date,
            clock,
            panel,
            icon,
            temperature,
            condition,
            range,
            last_clock: None,
            shown: None,
            fetched_at: 0,
            next_fetch: 0,
            fetching: false,
            discard_fetch: false,
        }))
    }
}

impl Home {
    fn update_clock(&mut self, current: Option<Clock>) {
        if current == self.last_clock {
            return;
        }
        self.last_clock = current;
        if let Some(t) = current {
            const DAYS: [&str; 7] = [
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ];
            let date = format!("{}, #e25a42 {}#", DAYS[t.weekday as usize], t.date % 100);
            let clock = format!("{:02}#e25a42 :{:02}#", t.hour, t.minute);
            text(self.date, &CString::new(date).unwrap());
            text(self.clock, &CString::new(clock).unwrap());
        } else {
            text(self.date, c"Waiting for time");
            text(self.clock, c"--#e25a42 :--#");
        }
    }

    fn show(&mut self, forecast: Option<Forecast>) {
        if self.shown == forecast {
            return;
        }
        self.shown = forecast;
        if let Some(f) = forecast {
            text(
                self.temperature,
                &CString::new(format!("{}°", f.degrees)).unwrap(),
            );
            text(self.condition, f.condition);
            text(
                self.range,
                &CString::new(format!("H: {}°   L: {}°", f.high, f.low)).unwrap(),
            );
            unsafe {
                dashboard_set_symbol(self.icon, f.symbol as u32);
            }
        }
        unsafe {
            dashboard_set_visible(self.panel, forecast.is_some());
        }
    }
}

pub(crate) fn local_date() -> Option<i32> {
    let mut t = Clock::default();
    unsafe { dashboard_clock_read(&mut t) }.then_some(t.date)
}

// All accesses to Home are serialized by LVGL's display lock, including fetch completion.
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaic_home_tick(model: *mut Home) {
    let home = unsafe { &mut *model };
    let mut t = Clock::default();
    let clock = unsafe { dashboard_clock_read(&mut t) }.then_some(t);
    home.update_clock(clock);
    home.usage.refresh(clock.map(|c| c.date));
    let online = unsafe { wifi_station_is_connected() };
    home.wifi.refresh(online);
    home.key_setup.tick(online);
    unsafe {
        (*home.calendar).tick(online, clock.is_some());
        (*home.flights).tick(online, clock.is_some());
    }
    if !online || clock.is_none() {
        home.show(None);
        home.next_fetch = 0;
        home.discard_fetch = home.fetching;
        return;
    }
    let now = now_seconds();
    if home
        .shown
        .is_some_and(|f| f.date != t.date || now - home.fetched_at >= MAX_AGE_SECS)
    {
        home.show(None);
        home.next_fetch = 0;
    }
    if !home.fetching && now >= home.next_fetch {
        home.discard_fetch = false;
        home.next_fetch = now + RETRY_SECS;
        home.fetching = unsafe { dashboard_start_fetch(model.cast()) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mosaic_weather_worker(model: *mut Home) {
    let mut body = vec![0; 4096];
    let len = unsafe {
        dashboard_https_get(
            weather::URL.as_ptr(),
            body.as_mut_ptr(),
            body.len() as c_int,
        )
    };
    let result = usize::try_from(len)
        .ok()
        .and_then(|n| body.get(..n))
        .and_then(weather::parse);
    if unsafe { bsp_display_lock(-1) } {
        let home = unsafe { &mut *model };
        home.fetching = false;
        let now = now_seconds();
        let mut clock = Clock::default();
        if !unsafe { wifi_station_is_connected() } || home.discard_fetch {
            home.show(None);
            home.next_fetch = 0;
        } else if let Some(f) =
            result.filter(|f| unsafe { dashboard_clock_read(&mut clock) } && f.date == clock.date)
        {
            home.show(Some(f));
            home.fetched_at = now;
            home.next_fetch = now + REFRESH_SECS;
        } else {
            home.next_fetch = now + RETRY_SECS;
        }
        unsafe { bsp_display_unlock() };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mosaic_draw_weather(layer: Widget, x: i32, y: i32, kind: u32) {
    use Symbol::*;
    let is = |s: Symbol| kind == s as u32;
    let rect = |dx, dy, w, h, r, color| unsafe {
        dashboard_round_rect(layer, x + dx, y + dy, w, h, r, color)
    };
    let line = |x1, y1, x2, y2, w, color| unsafe {
        dashboard_stroke(layer, x + x1, y + y1, x + x2, y + y2, w, color)
    };
    if is(Sun) {
        rect(18, 15, 34, 34, 17, CREAM);
        for (x1, y1, x2, y2) in [
            (35, 3, 35, 9),
            (35, 55, 35, 61),
            (6, 32, 12, 32),
            (58, 32, 64, 32),
            (14, 11, 18, 15),
            (52, 49, 56, 53),
            (14, 53, 18, 49),
            (52, 15, 56, 11),
        ] {
            line(x1, y1, x2, y2, 3, CREAM);
        }
        return;
    }
    if is(Moon) || is(PartlyCloudyNight) {
        rect(22, 5, 41, 41, 21, CREAM);
        rect(35, 1, 34, 34, 17, BACKGROUND);
        if is(Moon) {
            return;
        }
    }
    if is(PartlyCloudy) {
        rect(40, 3, 27, 27, 14, CORAL);
    }
    rect(3, 28, 61, 22, 11, CREAM);
    rect(12, 16, 29, 29, 15, CREAM);
    rect(26, 9, 36, 36, 18, CREAM);
    if is(Rain) {
        for x in [16, 34, 52] {
            line(x, 54, x - 4, 61, 3, CREAM);
        }
    } else if is(Snow) {
        for x in [14, 33, 52] {
            rect(x, 55, 5, 5, 3, CREAM);
        }
    } else if is(Fog) {
        line(10, 55, 57, 55, 3, CREAM);
        line(16, 62, 49, 62, 3, CREAM);
    } else if is(Storm) {
        line(38, 45, 31, 55, 4, CORAL);
        line(31, 55, 39, 55, 4, CORAL);
        line(39, 55, 32, 64, 4, CORAL);
    }
}
