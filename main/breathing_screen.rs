use crate::{
    audio,
    breathing::{Breathing, Phase, Reading},
    dashboard::{
        Widget, dashboard_group, dashboard_label, dashboard_set_visible, dashboard_style_home,
    },
    face::{capsule, smile},
    lvgl::*,
};
use alloc::boxed::Box;
use core::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char},
    ptr,
};

unsafe extern "C" {
    fn lv_obj_set_style_text_align(obj: Widget, align: u32, selector: u32);
    fn lv_label_set_text_fmt(label: Widget, fmt: *const c_char, ...);
    fn lv_obj_invalidate(obj: Widget) -> u32;
    fn lv_event_get_layer(event: Widget) -> Widget;
    fn lv_display_trigger_activity(display: Widget);
}

const INK: u32 = 0xedf7ff;
const MINT: u32 = 0x94e4cf;

pub(super) struct BreathingScreen {
    pub screen: Widget,
    face: Widget,
    origin: Cell<Widget>,
    drawing: Widget,
    title: Widget,
    hint: Widget,
    movement: Widget,
    detector: RefCell<Breathing>,
    shown: Cell<Option<Reading>>,
    available: Cell<bool>,
}

impl BreathingScreen {
    pub unsafe fn new(face: Widget) -> &'static Self {
        unsafe {
            let screen = lv_obj_create(ptr::null_mut());
            lv_obj_remove_flag(screen, SCROLLABLE);
            dashboard_style_home(screen, 0x101b20, INK);
            let label = |y, size, color| {
                let obj = dashboard_label(screen, 12, y, 456, size, color, false);
                lv_obj_set_style_text_align(obj, 2, 0); // LV_TEXT_ALIGN_CENTER
                obj
            };
            let title = label(44, 32, INK);
            let hint = label(96, 20, INK);
            let drawing = dashboard_group(screen, 85, 156, 310, 142);
            let movement = label(333, 32, MINT);
            let back = label(431, 14, INK);
            lv_label_set_text(back, c"Swipe right for Angle match or down for face".as_ptr());
            let view = Box::leak(Box::new(Self {
                screen,
                face,
                title,
                hint,
                drawing,
                movement,
                origin: Cell::new(ptr::null_mut()),
                detector: RefCell::default(),
                shown: Cell::default(),
                available: Cell::new(true),
            }));
            let data = ptr::from_ref(view).cast_mut().cast();
            lv_obj_add_event_cb(drawing, draw, DRAW_MAIN_END, data);
            lv_obj_add_event_cb(screen, back_swipe, GESTURE, data);
            lv_obj_add_event_cb(screen, tap, CLICKED, data);
            lv_obj_add_event_cb(screen, silence, SCREEN_UNLOAD_START, data);
            view
        }
    }

    pub fn open(&self) {
        unsafe {
            self.origin.set(lv_screen_active());
            self.detector.replace(Breathing::default());
            self.shown.set(None);
            self.render(if self.available.get() {
                Reading::default()
            } else {
                offline()
            });
            lv_screen_load(self.screen);
        }
    }

    pub fn unavailable(&self) {
        self.available.set(false);
        self.render(offline());
    }

    pub fn sample(&self, now: u32, sample: Option<[f32; 3]>) {
        if let Some(raw) = sample {
            if !self.available.replace(true) {
                self.detector.borrow_mut().sensor_recovered();
            }
            let reading = self.detector.borrow_mut().sample(now, raw);
            self.render(reading);
        } else {
            self.unavailable();
        }
    }

    fn render(&self, reading: Reading) {
        use Phase::*;
        let old = self.shown.replace(Some(reading));
        unsafe {
            if old.map(|v| v.phase) != Some(reading.phase) {
                audio::announce(Some(reading.phase));
                let (title, hint): (&CStr, &CStr) = match reading.phase {
                    Ready => (c"Tap to start", c"Rest Mosaic on your chest. Tap anywhere."),
                    AutoSettle => (c"Settling", c"Breathe out and let the board settle."),
                    GuidedSettle => (c"Breathe out", c"Let the board settle on your chest."),
                    LearnIn => (
                        c"Breathe in slowly",
                        c"Follow the face for one calibration breath.",
                    ),
                    LearnOut => (c"Breathe out slowly", c"Return to your resting position."),
                    Inhaling => (c"Inhaling", c"Tap for guided calibration."),
                    Exhaling => (c"Exhaling", c"Tap for guided calibration."),
                    Still => (
                        c"No clear movement",
                        c"Breathe normally. Tap for guided calibration.",
                    ),
                    Weak => (
                        c"Unclear signal",
                        c"Adjust the board on your chest.\nTap to try again.",
                    ),
                    Moved => (
                        c"Movement interrupted",
                        c"Settle the board on your chest.\nTap to recalibrate.",
                    ),
                    Offline => (c"Sensor unavailable", c"No accelerometer readings."),
                };
                lv_label_set_text(self.title, title.as_ptr());
                lv_label_set_text(self.hint, hint.as_ptr());
            }
            if old.is_none() || old.and_then(|v| v.mg) != reading.mg {
                dashboard_set_visible(self.movement, reading.mg.is_some());
                if let Some(mg) = reading.mg {
                    lv_label_set_text_fmt(self.movement, c"Motion  %d mg".as_ptr(), mg);
                }
            }
            if old.map(|v| v.expansion) != Some(reading.expansion) {
                lv_obj_invalidate(self.drawing);
            }
        }
    }
}

fn offline() -> Reading {
    Reading {
        phase: Phase::Offline,
        ..Reading::default()
    }
}

unsafe extern "C" fn silence(_: Widget) {
    audio::announce(None);
}

unsafe extern "C" fn tap(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<BreathingScreen>() };
    if view.available.get() {
        let reading = view.detector.borrow_mut().tap();
        view.render(reading);
    }
}

unsafe extern "C" fn back_swipe(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<BreathingScreen>();
        if let Some(target) = back_swipe_target(RIGHT, view.origin.get(), view.face) {
            lv_display_trigger_activity(ptr::null_mut());
            lv_screen_load(target);
        }
    }
}

unsafe extern "C" fn draw(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<BreathingScreen>() };
    let layer = unsafe { lv_event_get_layer(event) };
    let expansion = view.shown.get().unwrap_or_default().expansion;
    let lift = expansion / 3;
    for side in [-1, 1] {
        capsule(
            layer,
            240 + side * (63 + expansion / 2),
            207 - lift,
            38 + expansion / 4,
            22 + expansion,
        );
    }
    // A relaxed smile opens into a small O as the calibrated chest signal rises.
    if expansion < 6 {
        smile(layer, 240, 272 - lift, 8 - expansion);
    } else {
        capsule(
            layer,
            240,
            270 - lift,
            50 - expansion,
            6 + expansion * 3 / 4,
        );
    }
}
