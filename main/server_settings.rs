use crate::{dashboard::Widget, lvgl::*};
use alloc::{boxed::Box, ffi::CString, string::ToString};
use core::{
    ffi::{CStr, c_char, c_int},
    net::{Ipv4Addr, SocketAddrV4},
    ptr,
};

const KEY: &CStr = c"server";
const NAMESPACE: &CStr = c"mosaic_voice";
const DEFAULT_PORT: u16 = 8080;
const MAX_ADDRESS: usize = 48;

fn address(text: &str) -> Option<SocketAddrV4> {
    let text = text.trim();
    let authority = text
        .strip_prefix("http://")
        .unwrap_or(text)
        .trim_end_matches('/');
    let authority = authority.strip_suffix("/inference").unwrap_or(authority);
    let server = authority.parse::<SocketAddrV4>().ok().or_else(|| {
        authority
            .parse::<Ipv4Addr>()
            .ok()
            .map(|ip| SocketAddrV4::new(ip, DEFAULT_PORT))
    })?;
    let ip = server.ip();
    (server.port() != 0
        && !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_broadcast())
    .then_some(server)
}

unsafe extern "C" {
    fn nvs_open(namespace: *const c_char, mode: c_int, out: *mut u32) -> c_int;
    fn nvs_close(handle: u32);
    fn nvs_commit(handle: u32) -> c_int;
    fn nvs_get_str(handle: u32, key: *const c_char, out: *mut c_char, size: *mut usize) -> c_int;
    fn nvs_set_str(handle: u32, key: *const c_char, value: *const c_char) -> c_int;
    fn lv_button_create(parent: Widget) -> Widget;
    fn lv_obj_center(obj: Widget);
    fn lv_textarea_create(parent: Widget) -> Widget;
    fn lv_textarea_set_one_line(obj: Widget, on: bool);
    fn lv_textarea_set_max_length(obj: Widget, len: u32);
    fn lv_textarea_set_placeholder_text(obj: Widget, text: *const c_char);
    fn lv_textarea_set_text(obj: Widget, text: *const c_char);
    fn lv_textarea_get_text(obj: Widget) -> *const c_char;
    fn lv_keyboard_create(parent: Widget) -> Widget;
    fn lv_keyboard_set_textarea(keyboard: Widget, textarea: Widget);
}

pub(super) fn load() -> Option<SocketAddrV4> {
    let mut handle = 0;
    let mut buf = [0_u8; MAX_ADDRESS + 1];
    let mut len = buf.len();
    unsafe {
        if nvs_open(NAMESPACE.as_ptr(), 0, &mut handle) != 0 {
            return None;
        }
        let status = nvs_get_str(handle, KEY.as_ptr(), buf.as_mut_ptr().cast(), &mut len);
        nvs_close(handle);
        if status != 0 {
            return None;
        }
    }
    address(CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok()?)
}

fn store(server: SocketAddrV4) -> bool {
    let value = CString::new(server.to_string()).unwrap();
    let mut handle = 0;
    unsafe {
        if nvs_open(NAMESPACE.as_ptr(), 1, &mut handle) != 0 {
            return false;
        }
        let saved =
            nvs_set_str(handle, KEY.as_ptr(), value.as_ptr()) == 0 && nvs_commit(handle) == 0;
        nvs_close(handle);
        saved
    }
}

struct Form {
    screen: Widget,
    settings_screen: Widget,
    input: Widget,
    hint: Widget,
}

pub(super) unsafe fn button(parent: Widget, x: i32, y: i32, w: i32, title: &CStr) -> Widget {
    unsafe {
        let btn = lv_button_create(parent);
        lv_obj_set_pos(btn, x, y);
        lv_obj_set_size(btn, w, 54);
        let label = lv_label_create(btn);
        lv_label_set_text(label, title.as_ptr());
        lv_obj_center(label);
        btn
    }
}

pub(super) unsafe fn install(tile: Widget, settings_screen: Widget) {
    unsafe {
        let row = button(tile, 24, 185, 432, c"Transcription server");
        let screen = lv_obj_create(ptr::null_mut());
        lv_obj_remove_flag(screen, SCROLLABLE);
        let back = button(screen, 16, 16, 84, c"Back");
        let title = lv_label_create(screen);
        lv_label_set_text(title, c"Transcription server".as_ptr());
        lv_obj_set_pos(title, 122, 30);
        let input = lv_textarea_create(screen);
        lv_textarea_set_one_line(input, true);
        lv_textarea_set_max_length(input, MAX_ADDRESS as u32);
        lv_textarea_set_placeholder_text(input, c"192.168.1.25:8080".as_ptr());
        lv_obj_set_pos(input, 20, 85);
        lv_obj_set_size(input, 440, 58);
        let hint = lv_label_create(screen);
        lv_obj_set_pos(hint, 20, 153);
        lv_obj_set_width(hint, 295);
        let save = button(screen, 342, 151, 118, c"Save");
        let keyboard = lv_keyboard_create(screen);
        lv_obj_set_size(keyboard, 480, 246);
        lv_keyboard_set_textarea(keyboard, input);
        let form = Box::into_raw(Box::new(Form {
            screen,
            settings_screen,
            input,
            hint,
        }))
        .cast();
        lv_obj_add_event_cb(row, open, CLICKED, form);
        lv_obj_add_event_cb(back, close, CLICKED, form);
        lv_obj_add_event_cb(save, submit, CLICKED, form);
        lv_obj_add_event_cb(input, submit, 38, form); // LV_EVENT_READY
        lv_obj_add_event_cb(input, close, 39, form); // LV_EVENT_CANCEL
    }
}

unsafe extern "C" fn open(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        let saved = CString::new(load().map(|s| s.to_string()).unwrap_or_default()).unwrap();
        lv_textarea_set_text(form.input, saved.as_ptr());
        lv_label_set_text(form.hint, c"Mac Wi-Fi IP and port (default 8080)".as_ptr());
        lv_screen_load(form.screen);
    }
}

unsafe extern "C" fn close(event: Widget) {
    unsafe {
        lv_screen_load((*lv_event_get_user_data(event).cast::<Form>()).settings_screen);
    }
}

unsafe extern "C" fn submit(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        let value = CStr::from_ptr(lv_textarea_get_text(form.input));
        match value.to_str().ok().and_then(address) {
            Some(server) if store(server) => lv_screen_load(form.settings_screen),
            Some(_) => lv_label_set_text(form.hint, c"Could not save. Try again.".as_ptr()),
            None => lv_label_set_text(
                form.hint,
                c"Enter an IPv4 address and a valid port.".as_ptr(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_mac_ip_with_optional_port_or_http_url() {
        let default = "192.168.1.7:8080".parse::<SocketAddrV4>().unwrap();
        assert_eq!(address("192.168.1.7"), Some(default));
        assert_eq!(
            address(" http://192.168.1.7:8080/inference/ "),
            Some(default)
        );
        assert_eq!(address("10.0.1.42:9000").unwrap().port(), 9000);
        for invalid in [
            "",
            "127.0.0.1",
            "0.0.0.0",
            "192.168.1.7:0",
            "192.168.1.7:65536",
            "https://10.0.0.1",
            "10.0.0.1/load",
        ] {
            assert_eq!(address(invalid), None);
        }
    }
}
