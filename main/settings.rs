//! Settings menu and the list styling it shares with the Wi-Fi picker.
use crate::{
    dashboard::{Widget, dashboard_label, dashboard_style_home},
    device::Nvs,
    lvgl::*,
};
use alloc::{boxed::Box, format, string::String};
mod replies;
pub(crate) mod usage;
use core::{
    ffi::CStr,
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
pub(super) use replies::voice_enabled;

pub(super) const PAPER: u32 = 0xf8f9fb;
pub(super) const SURFACE: u32 = 0xffffff;
pub(super) const INK: u32 = 0x19212c;
pub(super) const MUTED: u32 = 0x526071;
const LINE: u32 = 0xdce1e8;
const ACCENT: u32 = 0x2457ac;
const TINT: u32 = 0xeef4fe;
pub(super) const ROW_HEIGHT: i32 = 66;

pub(super) const WIFI: &CStr = c"\u{f1eb}";
const CHECK: &CStr = c"\u{f00c}";
const NEXT: &CStr = c"\u{f054}";
const PRESSED_STATE: u32 = 1 << 7;
const DISABLED_STATE: u32 = 1 << 9;

#[repr(C)]
#[derive(Clone, Copy)]
struct Color {
    blue: u8,
    green: u8,
    red: u8,
}

unsafe extern "C" {
    fn lv_label_set_recolor(obj: Widget, enabled: bool);
    fn lv_color_hex(rgb: u32) -> Color;
    fn lv_obj_remove_style_all(obj: Widget);
    fn lv_obj_set_style_bg_color(obj: Widget, color: Color, selector: u32);
    fn lv_obj_set_style_bg_opa(obj: Widget, opacity: u8, selector: u32);
    fn lv_obj_set_style_text_color(obj: Widget, color: Color, selector: u32);
    fn lv_obj_set_style_width(obj: Widget, width: i32, selector: u32);
    fn lv_obj_set_style_radius(obj: Widget, value: i32, selector: u32);
    fn lv_obj_set_style_border_width(obj: Widget, value: i32, selector: u32);
    fn lv_obj_set_style_border_color(obj: Widget, color: Color, selector: u32);
    fn lv_obj_set_style_border_side(obj: Widget, side: u32, selector: u32);
    fn lv_obj_set_style_clip_corner(obj: Widget, clip: bool, selector: u32);
    fn lv_obj_set_scrollbar_mode(obj: Widget, mode: u32);
    fn lv_obj_set_flex_flow(obj: Widget, flow: u32);
    fn lv_obj_set_state(obj: Widget, state: u32, enabled: bool);
    fn lv_label_set_long_mode(obj: Widget, mode: u32);
    fn lv_button_create(parent: Widget) -> Widget;
    fn lv_pct(value: i32) -> i32;
    fn lv_obj_set_style_text_align(obj: Widget, align: u32, selector: u32);
}

pub(super) unsafe fn surface(obj: Widget, fill: u32, radius: i32) {
    unsafe {
        lv_obj_set_style_bg_color(obj, lv_color_hex(fill), 0);
        lv_obj_set_style_bg_opa(obj, 255, 0);
        lv_obj_set_style_radius(obj, radius, 0);
        lv_obj_set_style_border_width(obj, 1, 0);
        lv_obj_set_style_border_color(obj, lv_color_hex(LINE), 0);
    }
}

pub(super) unsafe fn action(
    parent: Widget,
    x: i32,
    y: i32,
    width: i32,
    title: &CStr,
    click: Callback,
    primary: bool,
) -> Widget {
    unsafe {
        let button = action_button(parent, x, y, width, title, primary);
        lv_obj_add_event_cb(button, click, CLICKED, ptr::null_mut());
        button
    }
}

pub(super) unsafe fn action_button(
    parent: Widget,
    x: i32,
    y: i32,
    width: i32,
    title: &CStr,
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
        button
    }
}

pub(super) unsafe fn list(parent: Widget, y: i32, height: i32) -> Widget {
    unsafe {
        let list = lv_obj_create(parent);
        lv_obj_remove_style_all(list);
        lv_obj_set_pos(list, 20, y);
        lv_obj_set_size(list, 440, height);
        lv_obj_set_flex_flow(list, 1); // LV_FLEX_FLOW_COLUMN
        surface(list, SURFACE, 10);
        lv_obj_set_style_clip_corner(list, true, 0);
        lv_obj_set_scrollbar_mode(list, 2); // LV_SCROLLBAR_MODE_ACTIVE
        const SCROLLBAR: u32 = 0x010000;
        lv_obj_set_style_width(list, 3, SCROLLBAR);
        lv_obj_set_style_bg_color(list, lv_color_hex(MUTED), SCROLLBAR);
        lv_obj_set_style_bg_opa(list, 160, SCROLLBAR);

        list
    }
}

pub(super) struct Row {
    pub button: Widget,
    pub subtitle: Widget,
}

pub(super) unsafe fn row(
    list: Widget,
    symbol: &CStr,
    title: &CStr,
    detail: &CStr,
    connected: bool,
    enabled: bool,
) -> Row {
    unsafe {
        let row = lv_button_create(list);
        lv_obj_remove_style_all(row);
        lv_obj_set_size(row, lv_pct(100), ROW_HEIGHT);
        surface(row, if connected { TINT } else { SURFACE }, 0);
        lv_obj_set_style_border_side(row, 1, 0); // LV_BORDER_SIDE_BOTTOM
        lv_obj_set_style_bg_color(row, lv_color_hex(0xe1e9f5), PRESSED_STATE);
        if !enabled {
            lv_obj_set_state(row, DISABLED_STATE, true);
        }

        let symbol_color = if connected { ACCENT } else { MUTED };
        let icon = dashboard_label(row, 14, 20, 32, 20, symbol_color, false);
        lv_label_set_text(icon, symbol.as_ptr());

        let name = lv_label_create(row);
        lv_label_set_long_mode(name, 1); // LV_LABEL_LONG_MODE_DOTS
        lv_obj_set_pos(name, 52, 8);
        lv_obj_set_size(name, 334, 26);
        lv_label_set_text(name, title.as_ptr());
        lv_obj_set_style_text_color(name, lv_color_hex(if enabled { INK } else { MUTED }), 0);

        let subtitle = dashboard_label(row, 52, 38, 334, 14, MUTED, false);
        lv_label_set_recolor(subtitle, false);
        lv_label_set_long_mode(subtitle, 1); // Ellipsize dynamic values on a single line.
        lv_obj_set_size(subtitle, 334, 20);
        lv_label_set_text(subtitle, detail.as_ptr());
        if connected || enabled {
            let mark = dashboard_label(row, 399, 20, 30, 20, symbol_color, false);
            lv_label_set_text(mark, if connected { CHECK } else { NEXT }.as_ptr());
        }
        Row {
            button: row,
            subtitle,
        }
    }
}

// The picker receives the actual associated AP after scans and joins, including
// a successful join whose credentials could not be saved.
static PICKER_SSID: AtomicPtr<[u8; 32]> = AtomicPtr::new(ptr::null_mut());

pub(super) fn observe_connected_network(name: &CStr) {
    let mut ssid = [0; 32];
    let bytes = name.to_bytes();
    let len = bytes.len().min(ssid.len());
    ssid[..len].copy_from_slice(&bytes[..len]);
    let previous = PICKER_SSID.swap(Box::into_raw(Box::new(ssid)), Ordering::AcqRel);
    if !previous.is_null() {
        unsafe { drop(Box::from_raw(previous)) };
    }
}

fn saved_ssid() -> Option<[u8; 32]> {
    // last_good_v1 has a fixed layout: 32 SSID bytes, 64 password bytes and one
    // authentication byte. Keep only the SSID in the UI.
    let profile = Nvs::open(c"mosaic_wifi", false)?.read_bounded(c"last_good_v1", 97)?;
    (profile.len() == 97).then(|| profile[..32].try_into().unwrap())
}

pub(super) struct WifiSummary {
    subtitle: Widget,
    online: Option<bool>,
}

impl WifiSummary {
    pub fn refresh(&mut self, online: bool) {
        let pending = PICKER_SSID.swap(ptr::null_mut(), Ordering::AcqRel);
        let observed = (!pending.is_null()).then(|| *unsafe { Box::from_raw(pending) });
        if self.online == Some(online) && observed.is_none() {
            return;
        }
        self.online = Some(online);
        let ssid = observed
            .filter(|_| online)
            .or_else(saved_ssid)
            .unwrap_or_default();
        let end = ssid.iter().position(|&b| b == 0).unwrap_or(ssid.len());
        let name = String::from_utf8_lossy(&ssid[..end]).replace(char::is_control, " ");
        let value = if name.trim().is_empty() {
            "Choose a network".into()
        } else if online {
            name
        } else {
            format!("Offline - {name}")
        };
        set(self.subtitle, &value);
    }
}

pub(super) struct Entries {
    pub usage: usage::Page,
    pub wifi: WifiSummary,
    pub transcription: Row,
    pub api_key: Row,
    pub calendar: Row,
    pub planes: Row,
}

pub(super) unsafe fn install(tile: Widget, open_wifi: Callback) -> Entries {
    unsafe {
        dashboard_style_home(tile, PAPER, INK);
        let title = dashboard_label(tile, 20, 12, 440, 32, INK, false);
        lv_label_set_text(title, c"Settings".as_ptr());

        const MENU_HEIGHT: i32 = 55;
        let list = list(tile, 58, 7 * MENU_HEIGHT + 2);
        // Vertical drags on the menu belong to the Home/Settings tileview.
        lv_obj_remove_flag(list, SCROLLABLE);
        let entry = |symbol, title| {
            let item = row(list, symbol, title, c"", false, true);
            lv_obj_set_size(item.button, lv_pct(100), MENU_HEIGHT);
            lv_obj_set_pos(item.subtitle, 52, 33);
            lv_obj_set_size(item.subtitle, 334, 19);
            item
        };
        let wifi = entry(WIFI, c"Wi-Fi");
        lv_obj_add_event_cb(wifi.button, open_wifi, CLICKED, ptr::null_mut());
        let transcription = entry(c"\u{f01c}", c"Transcription server");
        let api_key = entry(c"\u{f11c}", c"OpenAI API key");
        replies::install(entry(c"\u{f028}", c"AI replies"));
        let usage = usage::install(entry(c"\u{f0e7}", c"AI usage"));
        let calendar = entry(c"\u{f00b}", c"Calendar");
        let planes = entry(c"\u{f124}", c"Nearby planes");

        let hint = dashboard_label(tile, 20, 451, 440, 14, MUTED, false);
        lv_obj_set_style_text_align(hint, 2, 0); // LV_TEXT_ALIGN_CENTER
        lv_label_set_text(hint, c"\u{f078}  Swipe down for Home".as_ptr());

        Entries {
            usage,
            wifi: WifiSummary {
                subtitle: wifi.subtitle,
                online: None,
            },
            transcription,
            api_key,
            calendar,
            planes,
        }
    }
}
