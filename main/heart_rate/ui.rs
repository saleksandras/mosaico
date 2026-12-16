use super::{Reading, Receiver, SETUP_RETRIES, Sensor, Stage, WifiTrial, transport};
use crate::{
    dashboard::{
        Widget, dashboard_group, dashboard_label, dashboard_round_rect, dashboard_set_visible,
        dashboard_style_home,
    },
    lvgl::*,
    settings::{self, INK, MUTED, PAPER, ROW_HEIGHT},
};
use alloc::{boxed::Box, ffi::CString, format, string::String};
use core::{
    cell::{Cell, RefCell},
    ptr,
};

const RED: u32 = 0xc1324a;
const BLUE: u32 = 0x2457ac;
const SETUP_POLL_MS: u32 = 20;
const NORMAL_POLL_MS: u32 = 100;
const BLUETOOTH: &core::ffi::CStr = c"\u{f293}";

unsafe extern "C" {
    #[cfg(target_os = "none")]
    fn lv_tiny_ttf_create_data(data: *const u8, bytes: usize, pixels: i32) -> Widget;
    fn lv_obj_set_style_text_font(obj: Widget, font: Widget, selector: u32);
    fn lv_obj_set_style_text_align(obj: Widget, align: u32, selector: u32);
    fn lv_obj_set_height(obj: Widget, height: i32);
    fn lv_label_set_recolor(label: Widget, enabled: bool);
    fn lv_label_set_long_mode(label: Widget, mode: u32);
    fn lv_obj_clean(obj: Widget);
    fn lv_obj_get_child(obj: Widget, index: i32) -> Widget;
    fn lv_obj_get_index(obj: Widget) -> i32;
    fn lv_event_get_current_target(event: Widget) -> Widget;
    fn lv_event_get_layer(event: Widget) -> Widget;
    fn lv_timer_create(cb: Callback, period: u32, data: Widget) -> Widget;
    fn lv_timer_get_user_data(timer: Widget) -> Widget;
    fn lv_timer_set_user_data(timer: Widget, data: Widget);
    fn lv_timer_set_period(timer: Widget, period: u32);
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DisplayState {
    stage: Stage,
    poll_ms: u32,
    reading: Option<Reading>,
    stream_seconds: i64,
    timing: super::LinkTiming,
    empty: bool,
    can_pause: bool,
}

pub(crate) struct HeartRateScreen {
    pub screen: Widget,
    timer: Widget,
    face: Widget,
    angle: Widget,
    receiver: RefCell<Receiver>,
    shown: Cell<Option<DisplayState>>,
    action: Widget,
    status: Widget,
    help: Widget,
    list: Widget,
    monitor: Widget,
    name: Widget,
    name_font: Widget,
    digits: Widget,
    small_digits: Widget,
    unit: Widget,
    detail: Widget,
    link_help: Widget,
    trial_button: Widget,
    wifi_note: Widget,
    timing: Widget,
}

impl HeartRateScreen {
    pub unsafe fn new(face: Widget, angle: Widget) -> &'static Self {
        unsafe {
            let screen = screen();
            dashboard_style_home(screen, PAPER, INK);
            let icon = dashboard_group(screen, 20, 16, 44, 48);
            lv_obj_add_event_cb(icon, heart, DRAW_MAIN_END, ptr::null_mut());
            set(
                dashboard_label(screen, 72, 20, 240, 32, INK, false),
                "Heart rate",
            );
            let button = settings::action_button(screen, 312, 16, 148, c"Scan again", false);
            let center = |parent, y, size, color| {
                let label = dashboard_label(parent, 20, y, 440, size, color, false);
                lv_obj_set_style_text_align(label, 2, 0);
                lv_label_set_recolor(label, false);
                label
            };
            let status = center(screen, 93, 20, BLUE);
            let list = settings::list(screen, 141, 270);
            let help = dashboard_group(screen, 0, 150, 480, 250);
            lv_label_set_text(center(help, 29, 32, BLUE), BLUETOOTH.as_ptr());
            set(
                center(help, 90, 20, INK),
                "Turn on Broadcast Heart Rate\non your watch or wake your sensor.",
            );
            set(
                center(help, 163, 14, MUTED),
                "Keep it nearby and select it when it appears.",
            );

            let monitor = dashboard_group(screen, 0, 128, 480, 304);
            let digits = center(monitor, 0, 162, INK);
            let small_digits = center(monitor, 48, 82, INK);
            let unit = center(monitor, 172, 20, RED);
            set(unit, "BPM");
            let detail = center(monitor, 164, 14, MUTED);
            let name = center(monitor, 230, 20, MUTED);
            let link_help = center(monitor, 15, 20, INK);
            let trial_button =
                settings::action_button(monitor, 80, 84, 320, c"Retry with Wi-Fi off", true);
            let wifi_note = center(monitor, 259, 14, MUTED);
            let timing = center(monitor, 202, 14, MUTED);
            // The built-in LVGL font lacks Latin accents used by e.g. “fēnix”.
            #[cfg(target_os = "none")]
            let name_font = {
                let data = include_bytes!(env!("MOSAIC_TRANSCRIPT_FONT"));
                lv_tiny_ttf_create_data(data.as_ptr(), data.len(), 20)
            };
            #[cfg(not(target_os = "none"))]
            let name_font: Widget = ptr::null_mut();
            if !name_font.is_null() {
                lv_obj_set_style_text_font(name, name_font, 0);
            }
            lv_label_set_long_mode(name, 1);
            lv_obj_set_height(name, 30);
            set(
                center(screen, 439, 14, MUTED),
                "Swipe right for Angle match or down for face",
            );
            let view = Box::leak(Box::new(Self {
                screen,
                timer: lv_timer_create(tick, NORMAL_POLL_MS, ptr::null_mut()),
                face,
                angle,
                receiver: RefCell::new(Receiver::new()),
                shown: Cell::default(),
                action: lv_obj_get_child(button, 0),
                status,
                help,
                list,
                monitor,
                name,
                name_font,
                digits,
                small_digits,
                unit,
                detail,
                link_help,
                trial_button,
                wifi_note,
                timing,
            }));
            let data = ptr::from_ref(view).cast_mut().cast();
            lv_obj_add_event_cb(screen, search, SCREEN_LOADED, data);
            lv_obj_add_event_cb(screen, leave, SCREEN_UNLOAD_START, data);
            lv_obj_add_event_cb(screen, navigate, GESTURE, data);
            lv_obj_add_event_cb(button, search, CLICKED, data);
            lv_obj_add_event_cb(trial_button, retry_without_wifi, CLICKED, data);
            lv_timer_set_user_data(view.timer, data);
            view
        }
    }

    fn sensor_row(&self, index: usize, sensor: Sensor) {
        unsafe {
            let mut button = lv_obj_get_child(self.list, index as i32);
            if button.is_null() {
                let detail = CString::new(sensor.id()).unwrap();
                button = settings::row(self.list, BLUETOOTH, c"", &detail, false, true).button;
                lv_obj_add_event_cb(
                    button,
                    choose,
                    CLICKED,
                    ptr::from_ref(self).cast_mut().cast(),
                );
                lv_obj_set_height(self.list, (ROW_HEIGHT * (index as i32 + 1) + 2).min(270));
            }
            // The name may arrive in a separate scan response after the row was added.
            let title = lv_obj_get_child(button, 1);
            if !self.name_font.is_null() {
                lv_obj_set_style_text_font(title, self.name_font, 0);
            }
            set(title, sensor.title());
        }
    }

    fn render(&self, rx: &Receiver, now: i64) {
        use Stage::*;
        let reading = rx.reading(now);
        let empty = rx.scan.sensors.is_empty();
        let can_pause = rx.can_pause_wifi();
        let poll_ms = match rx.stage {
            Starting | Scanning | PausingWifi | Connecting | Service | Characteristics
            | Descriptors | Subscribing | Retrying(_) => SETUP_POLL_MS,
            Receiving if rx.last.is_none() => SETUP_POLL_MS,
            _ => NORMAL_POLL_MS,
        };
        let key = DisplayState {
            stage: rx.stage,
            poll_ms,
            reading,
            stream_seconds: rx.stream_seconds(),
            timing: rx.timing,
            empty,
            can_pause,
        };
        let previous = self.shown.replace(Some(key));
        if previous == Some(key) {
            return;
        }
        if previous.map(|old| old.poll_ms) != Some(poll_ms) {
            unsafe { lv_timer_set_period(self.timer, poll_ms) };
        }
        let picking = rx.selected.is_none();
        let timed_status;
        let status = match rx.stage {
            Idle => return,
            Starting => "Starting Bluetooth...",
            Scanning if empty => "Looking for heart rate sensors...",
            Pick if empty => "No sensors found. Scan again.",
            Scanning | Pick => "Choose a heart rate sensor",
            PausingWifi => "Stopping Wi-Fi...",
            Connecting => "Connecting...",
            Service | Characteristics => "Finding heart rate...",
            Descriptors | Subscribing => "Enabling notifications...",
            Retrying(_) => "Reconnecting...",
            Failed(problem) => problem.message(),
            Receiving => match reading {
                Some(Reading::Bpm(_)) => {
                    let seconds = key.stream_seconds;
                    timed_status = format!(
                        "Live heart rate  •  {:02}:{:02}",
                        seconds / 60,
                        seconds % 60
                    );
                    &timed_status
                }
                Some(Reading::NoContact) => "Check sensor contact",
                None if rx.last.is_some() => "No recent reading",
                _ => "Waiting for heart rate...",
            },
            Error(message) => message,
        };
        set(self.status, status);
        unsafe {
            dashboard_set_visible(self.list, picking && !empty);
            dashboard_set_visible(self.help, picking && empty);
            dashboard_set_visible(self.monitor, !picking);
            set(
                self.action,
                if !picking && !matches!(rx.stage, Error(_) | Failed(_)) {
                    "Change"
                } else {
                    "Scan again"
                },
            );
            if let Some(sensor) = rx.selected {
                let name = sensor.title();
                let label;
                let title = match (rx.stage, rx.channels) {
                    (Receiving | Failed(_), super::nimble::Channels::Csa1) => {
                        label = format!("{name}  •  CSA 1");
                        &label
                    }
                    (Failed(_), super::nimble::Channels::Rejected(rc)) => {
                        label = format!("{name}  •  CSA error 0x{rc:03X}");
                        &label
                    }
                    _ => name,
                };
                set(self.name, title);
                let detail = match rx.stage {
                    Retrying(p) => Some(format!("Retry {} of {SETUP_RETRIES}  •  {p}", rx.retries)),
                    Failed(p) => Some(p.details(&rx.failures)),
                    Receiving if matches!(reading, Some(Reading::Waiting | Reading::NoContact)) => {
                        Some("Check the sensor fit. If using a watch,\nmake sure it shows a heart rate.".into())
                    }
                    _ => None,
                };
                dashboard_set_visible(self.detail, detail.is_some());
                if let Some(detail) = detail {
                    set(self.detail, &detail);
                }
                let bpm = match (rx.stage, reading) {
                    (Receiving, Some(Reading::Bpm(value))) => Some(value),
                    _ => None,
                };
                let small = bpm.is_some_and(|v| v > 999);
                let link_failed = matches!(rx.stage, Failed(p) if p.link_failed());
                dashboard_set_visible(self.trial_button, can_pause);
                dashboard_set_visible(self.link_help, link_failed);
                if link_failed {
                    set(
                        self.link_help,
                        if can_pause {
                            "Keep broadcasting. Wi-Fi will resume\nwhen you leave or if the retry fails."
                        } else {
                            "Keep the sensor close.\nRestart heart rate broadcasting,\nthen tap Scan again."
                        },
                    );
                }
                let diagnostics;
                let note = match rx.wifi {
                    WifiTrial::Off | WifiTrial::Finished if matches!(rx.stage, Failed(_)) => {
                        let signal = sensor
                            .signal
                            .map(|v| format!("  •  {v} dBm"))
                            .unwrap_or_default();
                        let test = if rx.wifi == WifiTrial::Finished {
                            "  •  Wi-Fi off for test"
                        } else {
                            ""
                        };
                        diagnostics = format!("{}{signal}{test}", transport::clock());
                        &diagnostics
                    }
                    WifiTrial::Off => "",
                    WifiTrial::Paused => "Wi-Fi off until you leave",
                    WifiTrial::Finished => "Wi-Fi restart requested",
                    WifiTrial::RestoreFailed => "Reconnect Wi-Fi in Settings",
                };
                let mut footer = String::from(note);
                if let Some(drop) = rx.last_drop {
                    use core::fmt::Write;
                    if !footer.is_empty() {
                        footer.push('\n');
                    }
                    let _ = write!(footer, "{drop}");
                    // This footer fits two lines. Keep Wi-Fi recovery messages visible.
                    if note.is_empty() {
                        match drop.last_update {
                            Some(record) => {
                                let _ = write!(footer, "\n{record}");
                            }
                            None => footer.push_str("\nNo timing update reported"),
                        }
                    }
                }
                set(self.wifi_note, &footer);
                let show_timing = bpm.is_some() && rx.timing.active.is_some();
                dashboard_set_visible(self.timing, show_timing);
                if show_timing && let Some(active) = rx.timing.active {
                    let ms = active.timeout_ms();
                    let text = match rx.timing.requested_ms {
                        Some(requested) => {
                            format!("Sensor requested {requested} ms  •  Active {ms} ms")
                        }
                        None => format!("Active link timeout {ms} ms"),
                    };
                    set(self.timing, &text);
                }
                dashboard_set_visible(self.digits, !small && !link_failed);
                dashboard_set_visible(self.small_digits, small);
                dashboard_set_visible(self.unit, bpm.is_some());
                let digits = if small {
                    self.small_digits
                } else {
                    self.digits
                };
                if let Some(value) = bpm {
                    set(digits, &format!("{value}"));
                } else {
                    set(digits, "--");
                }
            }
        }
    }
}

unsafe extern "C" fn heart(event: Widget) {
    unsafe {
        let layer = lv_event_get_layer(event);
        for x in [24, 40] {
            dashboard_round_rect(layer, x, 25, 20, 20, 10, RED);
        }
        for dy in 0..15 {
            dashboard_round_rect(layer, 27 + dy, 41 + dy, 30 - 2 * dy, 1, 0, RED);
        }
    }
}

unsafe extern "C" fn tick(timer: Widget) {
    let view = unsafe { &*lv_timer_get_user_data(timer).cast::<HeartRateScreen>() };
    let mut rx = view.receiver.borrow_mut();
    let now = transport::millis();
    // Drain completions even after leaving, including a late successful connection.
    while let Some((id, event)) = transport::poll() {
        if let Some(i) = rx.event(id, event, now) {
            view.sensor_row(i, rx.scan.sensors[i]);
        }
    }
    if rx.stage != Stage::Idle {
        rx.tick(now);
        if matches!(rx.stage, Stage::Failed(_) | Stage::Error(_)) {
            rx.resume_wifi();
        }
        view.render(&rx, now);
    }
}

unsafe extern "C" fn search(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<HeartRateScreen>() };
    let now = transport::millis();
    let mut rx = view.receiver.borrow_mut();
    rx.search(now);
    unsafe { lv_obj_clean(view.list) };
    view.shown.set(None);
    view.render(&rx, now);
}

unsafe extern "C" fn choose(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<HeartRateScreen>() };
    let index = unsafe { lv_obj_get_index(lv_event_get_current_target(event)) };
    let mut rx = view.receiver.borrow_mut();
    if !matches!(rx.stage, Stage::Scanning | Stage::Pick) {
        return;
    }
    if let Some(&sensor) = rx.scan.sensors.get(index as usize) {
        let now = transport::millis();
        rx.choose(sensor, now);
        view.render(&rx, now);
    }
}

unsafe extern "C" fn retry_without_wifi(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<HeartRateScreen>() };
    let mut rx = view.receiver.borrow_mut();
    let now = transport::millis();
    rx.retry_without_wifi(now);
    view.render(&rx, now);
}

unsafe extern "C" fn leave(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<HeartRateScreen>() };
    unsafe { lv_timer_set_period(view.timer, NORMAL_POLL_MS) };
    let mut rx = view.receiver.borrow_mut();
    rx.stop();
    rx.resume_wifi();
}

unsafe extern "C" fn navigate(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<HeartRateScreen>();
        if let Some(target) = back_swipe_target(RIGHT, view.angle, view.face) {
            lv_screen_load(target);
        }
    }
}
