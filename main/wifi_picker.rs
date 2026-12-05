//! Touch layout for the 480 × 480 picker. The station controller supplies scan
//! records and handles the actions below while holding the LVGL display lock.
use crate::{
    dashboard::{Widget, dashboard_label, dashboard_set_visible, dashboard_style_home},
    lvgl::*,
};
use alloc::vec::Vec;
use core::{
    ffi::{CStr, c_char},
    ptr,
};

const PAPER: u32 = 0xf8f9fb;
const SURFACE: u32 = 0xffffff;
const INK: u32 = 0x19212c;
const MUTED: u32 = 0x526071;
const LINE: u32 = 0xdce1e8;
const ACCENT: u32 = 0x2457ac;
const TINT: u32 = 0xeef4fe;
const ROW_HEIGHT: i32 = 66;
const LIST_HEIGHT: i32 = 290;

// LVGL's bundled Montserrat fonts include these symbols.
const BACK: &CStr = c"\u{f053}  Back";
const RESCAN: &CStr = c"\u{f021}  Rescan";
const WIFI: &CStr = c"\u{f1eb}";
const CHECK: &CStr = c"\u{f00c}";
const NEXT: &CStr = c"\u{f054}";

const PRESSED_STATE: u32 = 1 << 7;
const DISABLED_STATE: u32 = 1 << 9;
const READY: u32 = 38;
const CANCEL: u32 = 39;

#[repr(C)]
#[derive(Clone, Copy)]
struct Color {
    blue: u8,
    green: u8,
    red: u8,
}

unsafe extern "C" {
    fn lv_color_hex(rgb: u32) -> Color;
    fn lv_obj_remove_style_all(obj: Widget);
    fn lv_obj_set_style_bg_color(obj: Widget, color: Color, selector: u32);
    fn lv_obj_set_style_bg_opa(obj: Widget, opacity: u8, selector: u32);
    fn lv_obj_set_style_text_color(obj: Widget, color: Color, selector: u32);
    fn lv_label_set_recolor(obj: Widget, enabled: bool);
    fn lv_obj_clean(obj: Widget);
    fn lv_obj_scroll_to_y(obj: Widget, y: i32, animation: u32);
    fn wifi_picker_network_at(records: Widget, index: u16) -> Network;
    fn lv_obj_set_style_width(obj: Widget, width: i32, selector: u32);
    fn lv_obj_set_style_radius(obj: Widget, value: i32, selector: u32);
    fn lv_obj_set_style_border_width(obj: Widget, value: i32, selector: u32);
    fn lv_obj_set_style_border_color(obj: Widget, color: Color, selector: u32);
    fn lv_obj_set_style_border_side(obj: Widget, side: u32, selector: u32);
    fn lv_obj_set_style_clip_corner(obj: Widget, clip: bool, selector: u32);
    fn lv_obj_set_height(obj: Widget, height: i32);
    fn lv_obj_set_scrollbar_mode(obj: Widget, mode: u32);
    fn lv_obj_set_flex_flow(obj: Widget, flow: u32);
    fn lv_obj_set_state(obj: Widget, state: u32, enabled: bool);
    fn lv_label_set_long_mode(obj: Widget, mode: u32);
    fn lv_button_create(parent: Widget) -> Widget;
    fn lv_pct(value: i32) -> i32;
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

unsafe fn surface(obj: Widget, fill: u32, radius: i32) {
    unsafe {
        lv_obj_set_style_bg_color(obj, lv_color_hex(fill), 0);
        lv_obj_set_style_bg_opa(obj, 255, 0);
        lv_obj_set_style_radius(obj, radius, 0);
        lv_obj_set_style_border_width(obj, 1, 0);
        lv_obj_set_style_border_color(obj, lv_color_hex(LINE), 0);
    }
}

unsafe fn action(
    parent: Widget,
    x: i32,
    y: i32,
    width: i32,
    title: &CStr,
    click: Callback,
    primary: bool,
) -> Widget {
    unsafe {
        let button = lv_button_create(parent);
        lv_obj_remove_style_all(button);
        lv_obj_set_pos(button, x, y);
        lv_obj_set_size(button, width, 48);
        surface(button, if primary { ACCENT } else { SURFACE }, 9);
        if primary {
            lv_obj_set_style_border_width(button, 0, 0);
        }
        let pressed = if primary { 0x194484 } else { TINT };
        lv_obj_set_style_bg_color(button, lv_color_hex(pressed), PRESSED_STATE);
        lv_obj_set_style_text_color(button, lv_color_hex(if primary { SURFACE } else { INK }), 0);
        lv_obj_set_style_text_color(button, lv_color_hex(MUTED), DISABLED_STATE);
        let label = lv_label_create(button);
        lv_label_set_text(label, title.as_ptr());
        lv_obj_center(label);
        lv_obj_add_event_cb(button, click, CLICKED, ptr::null_mut());
        button
    }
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

        let list = lv_obj_create(screen);
        lv_obj_remove_style_all(list);
        lv_obj_set_pos(list, 20, 170);
        lv_obj_set_size(list, 440, LIST_HEIGHT);
        lv_obj_set_flex_flow(list, 1); // LV_FLEX_FLOW_COLUMN
        surface(list, SURFACE, 10);
        lv_obj_set_style_clip_corner(list, true, 0);
        lv_obj_set_scrollbar_mode(list, 2); // LV_SCROLLBAR_MODE_ACTIVE
        const SCROLLBAR: u32 = 0x010000;
        lv_obj_set_style_width(list, 3, SCROLLBAR);
        lv_obj_set_style_bg_color(list, lv_color_hex(MUTED), SCROLLBAR);
        lv_obj_set_style_bg_opa(list, 160, SCROLLBAR);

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
        let row = lv_button_create(list);
        lv_obj_remove_style_all(row);
        lv_obj_set_size(row, lv_pct(100), ROW_HEIGHT);
        surface(row, if connected { TINT } else { SURFACE }, 0);
        lv_obj_set_style_border_side(row, 1, 0); // LV_BORDER_SIDE_BOTTOM
        lv_obj_set_style_bg_color(row, lv_color_hex(0xe1e9f5), PRESSED_STATE);
        if ap.supported {
            lv_obj_add_event_cb(row, choose, CLICKED, ap.record);
        } else {
            lv_obj_set_state(row, DISABLED_STATE, true);
        }

        let symbol_color = if connected { ACCENT } else { MUTED };
        let icon = dashboard_label(row, 14, 20, 32, 20, symbol_color, false);
        lv_label_set_text(icon, WIFI.as_ptr());

        let name = lv_label_create(row);
        lv_label_set_long_mode(name, 1); // LV_LABEL_LONG_MODE_DOTS
        lv_obj_set_pos(name, 52, 8);
        lv_obj_set_size(name, 334, 26);
        lv_label_set_text(name, ap.ssid);
        lv_obj_set_style_text_color(
            name,
            lv_color_hex(if ap.supported { INK } else { MUTED }),
            0,
        );

        let detail = match (ap.supported, ap.password_required) {
            (false, _) => c"Unsupported security",
            (true, true) => c"Password required",
            (true, false) => c"No password required",
        };
        let subtitle = dashboard_label(row, 52, 38, 334, 14, MUTED, false);
        lv_label_set_text(subtitle, detail.as_ptr());
        if connected || ap.supported {
            let mark = dashboard_label(row, 399, 20, 30, 20, symbol_color, false);
            lv_label_set_text(mark, if connected { CHECK } else { NEXT }.as_ptr());
        }
    }
}
