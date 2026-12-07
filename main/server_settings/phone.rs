//! One-time phone setup. The QR code contains only the temporary local URL.
use super::{Form, MAX_KEY, api_key, close, key_preview, open_key, vault};
use crate::{
    dashboard::{Widget, dashboard_label, dashboard_set_visible, dashboard_style_home},
    device::with_display_lock,
    lvgl::*,
    pairing::{self, Session, Submission},
    settings::{INK, MUTED, PAPER, action_button},
};
use alloc::{boxed::Box, format, string::String, sync::Arc};
use core::{
    cell::{Cell, RefCell},
    fmt::Write,
    ptr,
    sync::atomic::Ordering,
};
use zeroize::Zeroizing;

unsafe extern "C" {
    fn lv_obj_set_style_text_align(obj: Widget, align: u32, selector: u32);
    fn wifi_station_is_connected() -> bool;
    fn lv_tick_get() -> u32;
}

pub(crate) struct KeySetup {
    form: &'static Form,
    screen: Widget,
    qr: Widget,
    title: Widget,
    note: Widget,
    retry: Widget,
    manual: Widget,
    remove: Widget,
    warning: Widget,
    enable: Widget,
    confirm: Widget,
    slot: Cell<Option<vault::Binding>>,
    pressed: Cell<Option<u32>>,
    session: RefCell<Option<Arc<Session>>>,
}

pub(super) unsafe fn install(entry: Widget, form: &'static Form) -> &'static KeySetup {
    unsafe {
        let screen = screen();
        dashboard_style_home(screen, PAPER, INK);
        let back = action_button(screen, 20, 16, 98, c"Back", false);
        set(
            dashboard_label(screen, 141, 21, 325, 32, INK, false),
            "OpenAI API key",
        );
        let qr = pairing::qr_code(screen, 120, 69, 240);
        let title = dashboard_label(screen, 16, 312, 448, 20, INK, false);
        let note = dashboard_label(screen, 16, 342, 448, 14, MUTED, false);
        let warning = dashboard_label(screen, 16, 105, 448, 20, INK, false);
        for label in [title, note, warning] {
            lv_obj_set_style_text_align(label, 2, 0); // LV_TEXT_ALIGN_CENTER
        }
        let retry = action_button(screen, 118, 172, 244, c"Try again", true);
        let manual = action_button(screen, 20, 412, 440, c"Type on device", false);
        let remove = action_button(screen, 268, 412, 192, c"Remove key", false);
        let enable = action_button(screen, 65, 412, 350, c"Review encryption setup", true);
        let confirm = action_button(screen, 65, 245, 350, c"Hold 3 seconds to enable", true);
        // Dragging off the button must cancel an irreversible action.
        lv_obj_remove_flag(confirm, PRESS_LOCK);
        let ui = Box::leak(Box::new(KeySetup {
            form,
            screen,
            qr,
            title,
            note,
            retry,
            manual,
            remove,
            warning,
            enable,
            confirm,
            slot: Cell::default(),
            pressed: Cell::default(),
            session: RefCell::default(),
        }));
        let data = ptr::from_ref(ui).cast_mut().cast();
        let form_data = ptr::from_ref(form).cast_mut().cast();
        lv_obj_add_event_cb(entry, open, CLICKED, data);
        lv_obj_add_event_cb(retry, open, CLICKED, data);
        lv_obj_add_event_cb(screen, leave, SCREEN_UNLOAD_START, data);
        lv_obj_add_event_cb(back, close, CLICKED, form_data);
        lv_obj_add_event_cb(manual, open_key, CLICKED, form_data);
        lv_obj_add_event_cb(remove, remove_key, CLICKED, data);
        lv_obj_add_event_cb(enable, review, CLICKED, data);
        lv_obj_add_event_cb(confirm, press, PRESSED, data);
        lv_obj_add_event_cb(confirm, cancel_press, PRESS_LOST, data);
        lv_obj_add_event_cb(confirm, provision, CLICKED, data);
        ui
    }
}

impl KeySetup {
    fn stop(&self) {
        self.slot.set(None);
        self.pressed.set(None);
        if let Some(session) = self.session.take() {
            session.closed.store(true, Ordering::Release);
        }
    }

    fn unavailable(&self, reason: &str) {
        self.stop();
        unsafe {
            dashboard_set_visible(self.qr, false);
            dashboard_set_visible(self.retry, true);
        }
        set(self.title, reason);
        set(self.note, "You can also enter the key on Mosaic.");
    }

    pub(crate) fn tick(&self, online: bool) {
        let expired = self
            .session
            .borrow()
            .as_ref()
            .is_some_and(|s| !online || !s.active());
        if expired {
            self.unavailable(if online {
                "QR code expired"
            } else {
                "Wi-Fi disconnected"
            });
        }
    }
}

unsafe extern "C" fn open(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    start(ui);
}

fn start(ui: &'static KeySetup) {
    ui.stop();
    let state = vault::prepare();
    let saved = api_key();
    let ready = state == vault::State::Ready;
    unsafe {
        for item in [ui.qr, ui.retry, ui.confirm, ui.warning, ui.enable] {
            dashboard_set_visible(item, false);
        }
        dashboard_set_visible(ui.manual, ready);
        dashboard_set_visible(ui.remove, saved.is_some());
        lv_obj_set_width(ui.manual, if saved.is_some() { 236 } else { 440 });
        if lv_screen_active() != ui.screen {
            lv_screen_load(ui.screen);
        }
        match state {
            vault::State::Blank(binding) => {
                ui.slot.set(Some(binding));
                let id = binding.id;
                dashboard_set_visible(ui.warning, true);
                set(
                    ui.warning,
                    if binding.spare {
                        "Keep existing data\n\nMosaic found data in the original\nkey storage. It will leave that data\nuntouched and use a separate area."
                    } else {
                        "Protect your API key\n\nMosaic needs a hardware key to\nencrypt saved API keys. Existing keys\nwill move to encrypted storage."
                    },
                );
                set(ui.title, "One-time setup");
                set(
                    ui.note,
                    &format!("This permanently uses the free eFuse slot KEY{id}."),
                );
                if wifi_station_is_connected() {
                    dashboard_set_visible(ui.enable, true);
                } else {
                    set(ui.note, "Connect to Wi-Fi first, then reopen this screen.");
                }
                return;
            }
            vault::State::Error(reason) => {
                dashboard_set_visible(ui.retry, true);
                set(ui.title, reason);
                set(
                    ui.note,
                    match reason {
                        "No empty key storage" => {
                            "Both storage areas contain data. Nothing was erased.\nBack up the device before attempting recovery."
                        }
                        "Flash updated partition table" => {
                            "Run idf.py flash with the updated firmware.\nKeep your existing data."
                        }
                        _ => "Key access is off. Your stored data is unchanged.",
                    },
                );
                return;
            }
            vault::State::Ready => set(ui.form.key_subtitle, &key_preview(saved.as_deref())),
        }
        if !wifi_station_is_connected() {
            ui.unavailable("Connect to Wi-Fi to use your phone");
            return;
        }
    }
    set(ui.title, "Preparing secure setup...");
    set(ui.note, "Use a phone on the same Wi-Fi.");
    let saved = saved.is_some();
    let Some(session) = pairing::start_https(
        page(saved),
        "Key saved on Mosaic. You can close this page.",
        move |session, fingerprint| {
            let _ = with_display_lock(|| {
                if session.active() && unsafe { lv_screen_active() } == ui.screen {
                    ui.show_code(session, fingerprint, saved);
                }
            });
        },
        move |body, session| {
            let key = parse_key(body)?;
            with_display_lock(|| {
                // Closing this screen and saving a key both run under the display lock.
                if !session.active() || unsafe { lv_screen_active() } != ui.screen {
                    return Err("Setup closed. Scan a new code on Mosaic.");
                }
                if !vault::save(&key) {
                    return Err("Mosaic could not save the key. Please try again.");
                }
                set(ui.form.key_subtitle, &key_preview(Some(&key)));
                unsafe { lv_screen_load(ui.form.settings_screen) };
                Ok(Submission::Saved)
            })
            .unwrap_or(Err("Mosaic is busy. Please try again."))
        },
    ) else {
        ui.unavailable("Could not start phone setup");
        return;
    };
    ui.session.replace(Some(session));
}

impl KeySetup {
    fn show_code(&self, session: &Session, fingerprint: Option<[u8; 32]>, saved: bool) {
        let Some(fingerprint) = fingerprint else {
            self.unavailable("Check Wi-Fi and clock sync");
            return;
        };
        let url = session.url.as_bytes();
        if unsafe { lv_qrcode_update(self.qr, url.as_ptr(), url.len() as u32) } == 0 {
            self.unavailable("Could not display the QR code");
            return;
        }
        unsafe { dashboard_set_visible(self.qr, true) };
        set(
            self.title,
            if saved {
                "Scan to replace your key"
            } else {
                "Scan with your phone to add a key"
            },
        );
        let mut note = String::from("Check certificate SHA-256 before pasting");
        for row in fingerprint.chunks(16) {
            note.push('\n');
            for b in row {
                let _ = write!(note, "{b:02X}");
            }
        }
        set(self.note, &note);
    }
}

unsafe extern "C" fn review(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    let Some(binding) = ui.slot.get() else { return };
    let id = binding.id;
    unsafe {
        dashboard_set_visible(ui.enable, false);
        dashboard_set_visible(ui.confirm, true);
    }
    set(
        ui.warning,
        &format!(
            "Permanently program eFuse KEY{id}?\n\nThis cannot be undone. Keep Mosaic\nconnected to stable power."
        ),
    );
    set(ui.title, "Back cancels setup");
    set(
        ui.note,
        "Only the hardware key is permanent.\nYou can still replace or remove your API key.",
    );
}

unsafe extern "C" fn press(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    ui.pressed.set(Some(unsafe { lv_tick_get() }));
}

unsafe extern "C" fn cancel_press(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    ui.pressed.set(None);
}

unsafe extern "C" fn provision(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    let Some(started) = ui.pressed.take() else {
        return;
    };
    if unsafe { lv_screen_active() } != ui.screen
        || unsafe { lv_tick_get() }.wrapping_sub(started) < 3000
    {
        set(ui.title, "Hold for 3 seconds, then release");
        return;
    }
    let Some(binding) = ui.slot.take() else {
        return;
    };
    if let vault::State::Error(reason) = vault::provision(binding) {
        unsafe {
            dashboard_set_visible(ui.confirm, false);
            dashboard_set_visible(ui.warning, false);
            dashboard_set_visible(ui.retry, true);
        }
        set(ui.title, reason);
        set(ui.note, "Key access is off. Check storage before retrying.");
        return;
    }
    start(ui);
}

unsafe extern "C" fn leave(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    ui.stop();
}

unsafe extern "C" fn remove_key(event: Widget) {
    let ui = unsafe { &*lv_event_get_user_data(event).cast::<KeySetup>() };
    if vault::remove() {
        set(ui.form.key_subtitle, &key_preview(None));
        unsafe { lv_screen_load(ui.form.settings_screen) };
    } else {
        set(ui.note, "Could not remove the key. Try again.");
    }
}

fn parse_key(body: &[u8]) -> Result<vault::Secret, &'static str> {
    const INVALID: &str = "Paste a single API key without spaces.";
    let value = core::str::from_utf8(body)
        .ok()
        .and_then(|s| s.strip_prefix("key="))
        .filter(|s| !s.contains('&'))
        .and_then(pairing::decode)
        .map(Zeroizing::new)
        .ok_or(INVALID)?;
    vault::Secret::parse(value.trim()).ok_or(INVALID)
}

fn page(saved: bool) -> String {
    let action = if saved { "Replace key" } else { "Save key" };
    format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>OpenAI API key · Mosaic</title>
<style>
*{{box-sizing:border-box}}body{{margin:0 auto;padding:2rem 1.25rem;max-width:30rem;background:#f8f9fb;color:#19212c;font:17px/1.45 system-ui,sans-serif}}
strong{{color:#2457ac}}h1{{font-size:1.75rem;margin:.4rem 0}}p{{color:#526071;margin:.6rem 0 1.4rem}}
form{{padding:1.2rem;border:1px solid #dce1e8;border-radius:14px;background:white}}
label,button{{font-weight:600}}input,button{{display:block;width:100%;padding:.85rem;font:inherit;border-radius:9px}}
input{{margin:.45rem 0 1rem;border:1px solid #8995a5}}button{{background:#2457ac;color:white;border:0;font-weight:600}}
small{{display:block;margin-top:1.25rem;color:#526071}}[role=alert]{{color:#a32b1a;font-weight:600}}
</style>
<strong>Mosaic</strong><h1>OpenAI API key</h1>
<p>Before pasting, compare the SHA-256 fingerprint in your browser’s certificate details with the one on Mosaic. If you cannot verify it, close this page and use <b>Type on device</b>.</p>
<form method="post" autocomplete="off">
<label>Project API key<input name="key" type="password" required maxlength="{MAX_KEY}" placeholder="Paste your key" autocomplete="off" autocapitalize="none" autocorrect="off" spellcheck="false" aria-describedby="privacy"></label>
<button>{action}</button></form>
<small id="privacy">This HTTPS link expires in five minutes. Mosaic encrypts the saved key and uses your API credits to answer voice transcripts.</small>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_form_decodes_pasted_keys_without_changing_punctuation() {
        let key = parse_key(b"key=+sk-proj-Ab_12%2B%26%23%3D%25-%0A").unwrap();
        assert_eq!(&*key, c"sk-proj-Ab_12+&#=%-");
        let full = format!("key={}", "a".repeat(MAX_KEY));
        assert_eq!(
            parse_key(full.as_bytes()).unwrap().to_bytes().len(),
            MAX_KEY
        );
        assert!(parse_key(format!("{full}b").as_bytes()).is_err());
    }

    #[test]
    fn malformed_submissions_do_not_echo_credentials() {
        for body in [
            "",
            "key=+",
            "secret=sk-test",
            "key=sk-test&key=other",
            "key=sk-test&extra=1",
            "key=sk-test+abc",
            "key=sk-test%00",
            "key=sk-test%0D%0AInjected%3A1",
            "key=sk-test%FF",
            "key=sk-test%2",
        ] {
            assert!(
                !parse_key(body.as_bytes())
                    .err()
                    .unwrap()
                    .contains("sk-test")
            );
        }
    }

    #[test]
    fn phone_form_uses_a_masked_post_and_distinguishes_replacement() {
        let new = page(false);
        assert!(new.contains(r#"<form method="post" autocomplete="off">"#));
        assert!(new.contains(r#"name="key" type="password""#));
        assert!(new.contains("<button>Save key</button>"));
        assert!(page(true).contains("<button>Replace key</button>"));
    }
}
