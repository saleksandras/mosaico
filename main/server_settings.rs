use crate::{dashboard::Widget, lvgl::*, settings::Row};
use alloc::{
    boxed::Box,
    ffi::CString,
    format,
    string::{String, ToString},
};
use core::{
    ffi::{CStr, c_char, c_int},
    net::{Ipv4Addr, SocketAddrV4},
    ptr,
};

const KEY: &CStr = c"server";
const API_KEY: &CStr = c"openai_key";
const MAX_KEY: usize = 512;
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
    fn nvs_erase_key(handle: u32, key: *const c_char) -> c_int;
    fn nvs_set_str(handle: u32, key: *const c_char, value: *const c_char) -> c_int;
    fn lv_button_create(parent: Widget) -> Widget;
    fn lv_obj_center(obj: Widget);
    fn lv_textarea_create(parent: Widget) -> Widget;
    fn lv_textarea_set_one_line(obj: Widget, on: bool);
    fn lv_textarea_set_max_length(obj: Widget, len: u32);
    fn lv_textarea_set_password_mode(obj: Widget, enabled: bool);
    fn lv_textarea_set_placeholder_text(obj: Widget, text: *const c_char);
    fn lv_textarea_set_text(obj: Widget, text: *const c_char);
    fn lv_textarea_get_text(obj: Widget) -> *const c_char;
    fn lv_keyboard_create(parent: Widget) -> Widget;
    fn lv_keyboard_set_textarea(keyboard: Widget, textarea: Widget);
}

fn read(key: &CStr, buf: &mut [u8]) -> Option<CString> {
    let mut handle = 0;
    let mut len = buf.len();
    unsafe {
        if nvs_open(NAMESPACE.as_ptr(), 0, &mut handle) != 0 {
            return None;
        }
        let status = nvs_get_str(handle, key.as_ptr(), buf.as_mut_ptr().cast(), &mut len);
        nvs_close(handle);
        if status != 0 {
            return None;
        }
    }
    Some(CStr::from_bytes_with_nul(buf.get(..len)?).ok()?.into())
}

pub(super) fn load() -> Option<SocketAddrV4> {
    address(read(KEY, &mut [0; MAX_ADDRESS + 1])?.to_str().ok()?)
}

pub(super) fn api_key() -> Option<CString> {
    read(API_KEY, &mut [0; MAX_KEY + 1]).filter(|s| valid_key(s))
}

fn valid_key(key: &CStr) -> bool {
    let bytes = key.to_bytes();
    !bytes.is_empty() && bytes.len() <= MAX_KEY && bytes.iter().all(u8::is_ascii_graphic)
}

fn store(key: &CStr, value: Option<&CStr>) -> bool {
    let mut handle = 0;
    unsafe {
        if nvs_open(NAMESPACE.as_ptr(), 1, &mut handle) != 0 {
            return false;
        }
        let status = match value {
            Some(value) => nvs_set_str(handle, key.as_ptr(), value.as_ptr()),
            None => nvs_erase_key(handle, key.as_ptr()),
        };
        let saved = status == 0 && nvs_commit(handle) == 0;
        nvs_close(handle);
        saved
    }
}

fn key_preview(key: Option<&CStr>) -> String {
    let Some(key) = key.and_then(|k| k.to_str().ok()) else {
        return "Set your key for AI answers".into();
    };
    let identifying = key
        .strip_prefix("sk-proj-")
        .or_else(|| key.strip_prefix("sk-"))
        .unwrap_or(key);
    // Stored keys are printable ASCII. Never display an entire short secret.
    match identifying.get(..4) {
        Some(prefix) if prefix.len() < identifying.len() => format!("***{prefix}"),
        _ => "***".into(),
    }
}

struct Form {
    server_subtitle: Widget,
    key_subtitle: Widget,
    screen: Widget,
    settings_screen: Widget,
    input: Widget,
    title: Widget,
    hint: Widget,
    remove: Widget,
    editing_key: core::cell::Cell<bool>,
}

impl Form {
    fn refresh_subtitles(&self) {
        let address = load().map_or_else(|| "Add Whisper server address".into(), |a| a.to_string());
        set(self.server_subtitle, &address);
        set(self.key_subtitle, &key_preview(api_key().as_deref()));
    }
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

pub(super) unsafe fn install(server_row: Row, key_row: Row, settings_screen: Widget) {
    unsafe {
        let screen = lv_obj_create(ptr::null_mut());
        lv_obj_remove_flag(screen, SCROLLABLE);
        let back = button(screen, 16, 16, 84, c"Back");
        let title = lv_label_create(screen);
        lv_obj_set_pos(title, 122, 30);
        let input = lv_textarea_create(screen);
        lv_textarea_set_one_line(input, true);
        lv_obj_set_pos(input, 20, 85);
        lv_obj_set_size(input, 440, 58);
        let hint = lv_label_create(screen);
        lv_obj_set_pos(hint, 20, 153);
        lv_obj_set_width(hint, 202);
        let remove = button(screen, 228, 151, 110, c"Remove");
        let save = button(screen, 342, 151, 118, c"Save");
        let keyboard = lv_keyboard_create(screen);
        lv_obj_set_size(keyboard, 480, 246);
        lv_keyboard_set_textarea(keyboard, input);
        let form = Box::new(Form {
            server_subtitle: server_row.subtitle,
            key_subtitle: key_row.subtitle,
            screen,
            settings_screen,
            input,
            title,
            hint,
            remove,
            editing_key: core::cell::Cell::new(false),
        });
        form.refresh_subtitles();
        let form = Box::into_raw(form).cast();
        lv_obj_add_event_cb(server_row.button, open_server, CLICKED, form);
        lv_obj_add_event_cb(key_row.button, open_key, CLICKED, form);
        lv_obj_add_event_cb(remove, remove_key, CLICKED, form);
        lv_obj_add_event_cb(back, close, CLICKED, form);
        lv_obj_add_event_cb(save, submit, CLICKED, form);
        lv_obj_add_event_cb(input, submit, 38, form); // LV_EVENT_READY
        lv_obj_add_event_cb(input, close, 39, form); // LV_EVENT_CANCEL
    }
}

unsafe extern "C" fn open_server(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        form.editing_key.set(false);
        lv_label_set_text(form.title, c"Transcription server".as_ptr());
        lv_textarea_set_password_mode(form.input, false);
        lv_textarea_set_max_length(form.input, MAX_ADDRESS as u32);
        lv_textarea_set_placeholder_text(form.input, c"192.168.1.25:8080".as_ptr());
        let saved = CString::new(load().map(|s| s.to_string()).unwrap_or_default()).unwrap();
        lv_textarea_set_text(form.input, saved.as_ptr());
        lv_obj_set_width(form.hint, 295);
        lv_label_set_text(form.hint, c"Mac Wi-Fi IP and port (default 8080)".as_ptr());
        crate::dashboard::dashboard_set_visible(form.remove, false);
        lv_screen_load(form.screen);
    }
}

unsafe extern "C" fn open_key(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        form.editing_key.set(true);
        let saved = api_key().is_some();
        lv_label_set_text(form.title, c"OpenAI API key".as_ptr());
        lv_textarea_set_text(form.input, c"".as_ptr());
        lv_textarea_set_password_mode(form.input, true);
        lv_textarea_set_max_length(form.input, MAX_KEY as u32);
        let placeholder = if saved {
            c"Enter a replacement key"
        } else {
            c"Enter your API key"
        };
        lv_textarea_set_placeholder_text(form.input, placeholder.as_ptr());
        lv_obj_set_width(form.hint, if saved { 200 } else { 295 });
        let hint = if saved {
            c"Key saved on device"
        } else {
            c"Save to send transcripts to OpenAI."
        };
        lv_label_set_text(form.hint, hint.as_ptr());
        crate::dashboard::dashboard_set_visible(form.remove, saved);
        lv_screen_load(form.screen);
    }
}

unsafe extern "C" fn close(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        lv_textarea_set_text(form.input, c"".as_ptr());
        lv_screen_load(form.settings_screen);
    }
}

unsafe extern "C" fn remove_key(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        if store(API_KEY, None) {
            set(form.key_subtitle, &key_preview(None));
            close(event);
        } else {
            lv_label_set_text(form.hint, c"Could not remove key.".as_ptr());
        }
    }
}

unsafe extern "C" fn submit(event: Widget) {
    unsafe {
        let form = &*lv_event_get_user_data(event).cast::<Form>();
        let value = CStr::from_ptr(lv_textarea_get_text(form.input));
        let (saved, subtitle, preview) = if form.editing_key.get() {
            if !valid_key(value) {
                lv_label_set_text(form.hint, c"Enter a key without spaces.".as_ptr());
                return;
            }
            (
                store(API_KEY, Some(value)),
                form.key_subtitle,
                key_preview(Some(value)),
            )
        } else {
            let Some(server) = value.to_str().ok().and_then(address) else {
                lv_label_set_text(
                    form.hint,
                    c"Enter an IPv4 address and a valid port.".as_ptr(),
                );
                return;
            };
            let address = server.to_string();
            let saved = store(KEY, Some(&CString::new(address.as_str()).unwrap()));
            (saved, form.server_subtitle, address)
        };
        if saved {
            set(subtitle, &preview);
            close(event);
        } else {
            lv_label_set_text(form.hint, c"Could not save. Try again.".as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_shows_only_the_first_four_identifying_characters() {
        assert_eq!(key_preview(None), "Set your key for AI answers");
        assert_eq!(key_preview(Some(c"sk-proj-Ab3xSecret")), "***Ab3x");
        assert_eq!(key_preview(Some(c"sk-Z9#aSecret")), "***Z9#a");
        assert_eq!(key_preview(Some(c"AbcdSecret")), "***Abcd");
        assert_eq!(key_preview(Some(c"sk-proj-Abcd")), "***");
        assert_eq!(key_preview(Some(c"x")), "***");
    }

    #[test]
    fn accepts_printable_keys_and_rejects_empty_or_injected_headers() {
        assert!(valid_key(c"sk-proj-Example_123"));
        assert!(!valid_key(c""));
        assert!(!valid_key(c"sk-ab c"));
        assert!(!valid_key(c"key\r\nInjected: header"));
        assert!(!valid_key(&CString::new("x".repeat(MAX_KEY + 1)).unwrap()));
    }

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
