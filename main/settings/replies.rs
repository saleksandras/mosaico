use super::*;
use core::sync::atomic::AtomicBool;

const NS: &CStr = c"mosaic_voice";
const MODE: &CStr = c"realtime";
static VOICE: AtomicBool = AtomicBool::new(false);

pub(crate) fn voice_enabled() -> bool {
    VOICE.load(Ordering::Relaxed)
}

fn stored_voice(value: Option<&[u8]>) -> bool {
    value == Some(b"true")
}

struct Picker {
    menu: Widget,
    page: Widget,
    subtitle: Widget,
    status: Widget,
    text: Widget,
    voice: Widget,
}

impl Picker {
    fn refresh(&self) {
        let enabled = voice_enabled();
        let name = if enabled {
            "Realtime voice"
        } else {
            "Text only"
        };
        set(self.subtitle, name);
        set(self.status, &format!("Selected: {name}"));
        unsafe {
            surface(self.text, if enabled { SURFACE } else { TINT }, 9);
            surface(self.voice, if enabled { TINT } else { SURFACE }, 9);
        }
    }

    fn choose(&self, voice: bool) {
        if voice != voice_enabled() {
            if !Nvs::open(NS, true).is_some_and(|db| db.store(MODE, Some(&voice))) {
                set(self.status, "Could not save. Try again.");
                return;
            }
            VOICE.store(voice, Ordering::Relaxed);
        }
        self.refresh();
        unsafe { lv_screen_load(self.menu) };
    }
}

unsafe extern "C" fn open(event: Widget) {
    unsafe {
        let picker = &*lv_event_get_user_data(event).cast::<Picker>();
        picker.refresh();
        lv_screen_load(picker.page);
    }
}
unsafe extern "C" fn back(event: Widget) {
    unsafe { lv_screen_load(lv_event_get_user_data(event)) };
}
unsafe extern "C" fn text_only(event: Widget) {
    unsafe { &*lv_event_get_user_data(event).cast::<Picker>() }.choose(false);
}
unsafe extern "C" fn realtime(event: Widget) {
    unsafe { &*lv_event_get_user_data(event).cast::<Picker>() }.choose(true);
}

pub(super) unsafe fn install(row: Row) {
    unsafe extern "C" {
        fn lv_obj_get_screen(obj: Widget) -> Widget;
    }
    let saved = Nvs::open(NS, false).and_then(|db| db.read_bounded(MODE, 5));
    VOICE.store(stored_voice(saved.as_deref()), Ordering::Relaxed);
    unsafe {
        let menu = lv_obj_get_screen(row.button);
        let page = screen();
        dashboard_style_home(page, PAPER, INK);
        let cancel = action_button(page, 20, 16, 98, c"Back", false);
        lv_obj_add_event_cb(cancel, back, CLICKED, menu);
        set(
            dashboard_label(page, 142, 21, 310, 32, INK, false),
            "AI replies",
        );
        let text = action_button(page, 20, 86, 440, c"Text only", false);
        set(
            dashboard_label(page, 28, 145, 424, 20, MUTED, false),
            "Whisper on your Mac transcribes.\nReplies appear on screen.",
        );
        let voice = action_button(page, 20, 220, 440, c"Realtime voice", false);
        set(
            dashboard_label(page, 28, 279, 424, 20, MUTED, false),
            "Hold AI to send audio to OpenAI.\nHear an AI-generated voice and see\ncaptions. Uses your OpenAI API credits.",
        );
        let status = dashboard_label(page, 20, 413, 440, 20, ACCENT, false);
        lv_obj_set_style_text_align(status, 2, 0);
        let picker = Box::new(Picker {
            menu,
            page,
            subtitle: row.subtitle,
            status,
            text,
            voice,
        });
        picker.refresh();
        let data = Box::into_raw(picker).cast();
        lv_obj_add_event_cb(row.button, open, CLICKED, data);
        lv_obj_add_event_cb(text, text_only, CLICKED, data);
        lv_obj_add_event_cb(voice, realtime, CLICKED, data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_opt_in_sends_microphone_audio_to_openai() {
        for stored in [None, Some(b"false".as_slice()), Some(b"1"), Some(b"tru")] {
            assert!(!stored_voice(stored));
        }
        assert!(stored_voice(Some(b"true")));
    }
}
