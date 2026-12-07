//! Touch layout for the 480 × 480 picker. The station controller supplies scan
//! records and handles the actions below while holding the LVGL display lock.
use crate::{
    dashboard::{Widget, dashboard_label, dashboard_set_visible, dashboard_style_home},
    lvgl::*,
    settings::{self, INK, MUTED, PAPER, ROW_HEIGHT, SURFACE, WIFI, action, surface},
};
use alloc::vec::Vec;
use core::{
    ffi::{CStr, c_char},
    ptr,
};

const LIST_HEIGHT: i32 = 290;
const BACK: &CStr = c"\u{f053}  Back";
const RESCAN: &CStr = c"\u{f021}  Rescan";
const READY: u32 = 38;
const CANCEL: u32 = 39;

unsafe extern "C" {
    fn lv_label_set_recolor(obj: Widget, enabled: bool);
    fn lv_obj_clean(obj: Widget);
    fn lv_obj_scroll_to_y(obj: Widget, y: i32, animation: u32);
    fn wifi_picker_network_at(records: Widget, index: u16) -> Network;
    fn lv_obj_set_height(obj: Widget, height: i32);
    fn lv_label_set_long_mode(obj: Widget, mode: u32);
    fn lv_textarea_create(parent: Widget) -> Widget;
    fn lv_textarea_set_password_mode(obj: Widget, enabled: bool);
    fn lv_textarea_set_one_line(obj: Widget, enabled: bool);
    fn lv_textarea_set_max_length(obj: Widget, length: u32);
    fn lv_textarea_set_placeholder_text(obj: Widget, text: *const c_char);
    fn lv_keyboard_create(parent: Widget) -> Widget;
    fn lv_keyboard_set_textarea(keyboard: Widget, field: Widget);
}

// Returned to the existing scanner and password controller in wifi_picker.c.
#[repr(C)]
pub(super) struct PickerWidgets {
    screen: Widget,
    rescan: Widget,
    status: Widget,
    list: Widget,
    password: Widget,
    keyboard: Widget,
    connect: Widget,
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn mosaic_wifi_picker_create(
    back: Callback,
    scan: Callback,
    join: Callback,
) -> PickerWidgets {
    unsafe {
        let screen = screen();
        dashboard_style_home(screen, PAPER, INK);
        action(screen, 20, 16, 104, BACK, back, false);
        let rescan = action(screen, 322, 16, 138, RESCAN, scan, false);

        let title = dashboard_label(screen, 20, 78, 440, 32, INK, false);
        lv_label_set_text(title, c"Wi-Fi".as_ptr());
        let status = dashboard_label(screen, 21, 124, 438, 14, MUTED, false);
        lv_label_set_long_mode(status, 0); // Wrap status and password prompts.
        lv_label_set_recolor(status, false); // SSIDs are literal text.

        let list = settings::list(screen, 170, LIST_HEIGHT);

        let password = lv_textarea_create(screen);
        lv_textarea_set_one_line(password, true);
        lv_textarea_set_password_mode(password, true);
        lv_textarea_set_max_length(password, 64);
        lv_textarea_set_placeholder_text(password, c"Password".as_ptr());
        lv_obj_set_pos(password, 20, 175);
        lv_obj_set_size(password, 302, 50);
        surface(password, SURFACE, 9);
        let connect = action(screen, 332, 176, 128, c"Connect", join, true);
        let keyboard = lv_keyboard_create(screen);
        lv_obj_set_size(keyboard, 480, 238); // LVGL anchors the keyboard at the bottom.
        lv_keyboard_set_textarea(keyboard, password);
        lv_obj_add_event_cb(password, join, READY, ptr::null_mut());
        lv_obj_add_event_cb(keyboard, back, CANCEL, ptr::null_mut());
        PickerWidgets {
            screen,
            rescan,
            status,
            list,
            password,
            keyboard,
            connect,
        }
    }
}

// The pointers borrow an ESP-IDF AP record. Only scan records are attached
// to rows, which the controller destroys before freeing those records.
#[repr(C)]
struct Network {
    record: Widget,
    ssid: *const c_char,
    bssid: *const [u8; 6],
    authmode: u32,
    password_required: bool,
    supported: bool,
}

impl Network {
    fn name(&self) -> &CStr {
        unsafe { CStr::from_ptr(self.ssid) }
    }

    fn same_network(&self, other: &Self) -> bool {
        self.authmode == other.authmode && self.name() == other.name()
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn mosaic_wifi_picker_networks(
    list: Widget,
    records: Widget,
    count: u16,
    connected: Widget,
    choose: Callback,
) -> bool {
    unsafe {
        lv_obj_clean(list);
        let current = (!connected.is_null()).then(|| wifi_picker_network_at(connected, 0));
        if let Some(ap) = &current {
            settings::observe_connected_network(ap.name());
        }
        let mut networks: Vec<Network> = Vec::new();
        let mut active = None;
        for i in 0..count {
            let ap = wifi_picker_network_at(records, i);
            if ap.name().to_bytes().is_empty() {
                continue;
            }
            // Mixed-mode access points may report a different negotiated auth mode.
            // Match the radio first, then flag its representative in the list.
            let is_current_radio = current.as_ref().is_some_and(|c| *c.bssid == *ap.bssid);
            let existing = networks.iter().position(|row| row.same_network(&ap));
            if is_current_radio {
                active = Some(existing.unwrap_or(networks.len()));
            }
            if existing.is_none() {
                networks.push(ap);
            }
        }
        let active = active.or_else(|| {
            current
                .as_ref()
                .and_then(|c| networks.iter().position(|row| row.same_network(c)))
        });
        if let Some(i) = active {
            network_row(list, &networks[i], true, choose);
        }
        for (i, ap) in networks.iter().enumerate() {
            if Some(i) != active {
                network_row(list, ap, false, choose);
            }
        }
        let content_height = ROW_HEIGHT * networks.len() as i32 + 2; // Include the list border.
        lv_obj_set_height(list, content_height.min(LIST_HEIGHT));
        lv_obj_scroll_to_y(list, 0, 0);
        dashboard_set_visible(list, !networks.is_empty());
        !networks.is_empty()
    }
}

unsafe fn network_row(list: Widget, ap: &Network, connected: bool, choose: Callback) {
    unsafe {
        let detail = match (ap.supported, ap.password_required) {
            (false, _) => c"Unsupported security",
            (true, true) => c"Password required",
            (true, false) => c"No password required",
        };
        let row = settings::row(list, WIFI, ap.name(), detail, connected, ap.supported);
        if ap.supported {
            lv_obj_add_event_cb(row.button, choose, CLICKED, ap.record);
        }
    }
}
