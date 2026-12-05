use crate::{
    audio,
    breathing::{BREATHS, Breathing, CalibrationIssue, Phase, Reading},
    breathing_recording::{Recording, Response},
    dashboard::{
        Widget, dashboard_group, dashboard_label, dashboard_set_visible, dashboard_style_home,
    },
    device::with_display_lock,
    face::{capsule, smile},
    lvgl::*,
    pairing::{self, Session},
    server_settings::button,
};
use alloc::{boxed::Box, sync::Arc};
use core::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char},
    ptr,
    sync::atomic::Ordering,
};

unsafe extern "C" {
    fn lv_tick_get() -> u32;
    fn lv_event_stop_bubbling(event: Widget);
    fn lv_obj_add_flag(obj: Widget, flags: u32);
    fn lv_obj_set_height(obj: Widget, height: i32);
    fn lv_obj_set_style_shadow_width(obj: Widget, width: i32, selector: u32);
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
    record_status: Widget,
    qr_panel: Widget,
    qr: Widget,
    recording: RefCell<Option<(Arc<Session>, Recording)>>,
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
            let label = |parent, y, size, color| {
                let obj = dashboard_label(parent, 12, y, 456, size, color, false);
                lv_obj_set_style_text_align(obj, 2, 0); // LV_TEXT_ALIGN_CENTER
                obj
            };
            let title = label(screen, 44, 32, INK);
            let hint = label(screen, 96, 20, INK);
            let drawing = dashboard_group(screen, 85, 156, 310, 142);
            let movement = label(screen, 298, 32, MINT);
            let record_status = label(screen, 339, 14, MINT);
            let action = |parent, text: &CStr| {
                let btn = button(parent, 64, 361, 352, text);
                lv_obj_set_height(btn, 64);
                lv_obj_set_style_shadow_width(btn, 0, 0);
                btn
            };
            let record_button = action(screen, c"Record with laptop");
            let back = label(screen, 439, 14, INK);
            lv_label_set_text(
                back,
                c"Swipe right for Angle match or down for face".as_ptr(),
            );
            // Stay on the breathing screen so samples and spoken cues continue while scanning.
            let qr_panel = dashboard_group(screen, 0, 0, 480, 434);
            dashboard_style_home(qr_panel, 0x101b20, INK);
            const CLICKABLE: u32 = 1 << 1;
            lv_obj_add_flag(qr_panel, CLICKABLE);
            lv_label_set_text(
                label(qr_panel, 6, 32, INK),
                c"Scan to open recording".as_ptr(),
            );
            lv_label_set_text(
                label(qr_panel, 46, 20, INK),
                c"Use a device on the same Wi-Fi.".as_ptr(),
            );
            // Pad the canvas so scanners see a full white quiet zone on the dark screen.
            let paper = dashboard_group(qr_panel, 100, 75, 280, 280);
            dashboard_style_home(paper, 0xffffff, 0x000000);
            let qr = pairing::qr_code(paper, 20, 20, 240);
            let close = action(qr_panel, c"Back to breathing");
            dashboard_set_visible(qr_panel, false);
            let view = Box::leak(Box::new(Self {
                screen,
                face,
                title,
                hint,
                drawing,
                movement,
                record_status,
                qr_panel,
                qr,
                recording: RefCell::default(),
                origin: Cell::new(ptr::null_mut()),
                detector: RefCell::default(),
                shown: Cell::default(),
                available: Cell::new(true),
            }));
            let data = ptr::from_ref(view).cast_mut().cast();
            lv_obj_add_event_cb(drawing, draw, DRAW_MAIN_END, data);
            lv_obj_add_event_cb(screen, back_swipe, GESTURE, data);
            lv_obj_add_event_cb(screen, tap, CLICKED, data);
            lv_obj_add_event_cb(record_button, record, CLICKED, data);
            lv_obj_add_event_cb(close, close_qr, CLICKED, data);
            lv_obj_add_event_cb(screen, leave, SCREEN_UNLOAD_START, data);
            view
        }
    }

    pub fn open(&self) {
        unsafe {
            self.origin.set(lv_screen_active());
            self.detector.replace(Breathing::default());
            self.shown.set(None);
            dashboard_set_visible(self.qr_panel, false);
            set(self.record_status, "");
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
        let reading = if let Some(raw) = sample {
            if !self.available.replace(true) {
                self.detector.borrow_mut().sensor_recovered();
            }
            self.detector.borrow_mut().sample(now, raw)
        } else {
            self.available.set(false);
            offline()
        };
        let mut active = self.recording.borrow_mut();
        if let Some((session, trace)) = active.as_mut() {
            if session.active() {
                trace.sample(now, sample, reading.phase);
            } else {
                *active = None;
                unsafe { dashboard_set_visible(self.qr_panel, false) };
                set(
                    self.record_status,
                    "Session expired. Tap Record with laptop to retry.",
                );
            }
        }
        self.render(reading);
    }

    fn show_qr(&self, session: &Session) {
        let url = session.url.as_bytes();
        unsafe {
            if lv_qrcode_update(self.qr, url.as_ptr(), url.len() as u32) != 0 {
                set(self.record_status, "");
                dashboard_set_visible(self.qr_panel, true);
            } else {
                set(
                    self.record_status,
                    "Could not display the QR code. Tap to retry.",
                );
            }
        }
    }

    fn render(&self, reading: Reading) {
        use Phase::*;
        let old = self.shown.replace(Some(reading));
        unsafe {
            if old.map(|v| v.phase) != Some(reading.phase) {
                audio::announce(old.map(|r| r.phase), Some(reading.phase));
                let (title, hint): (&CStr, &CStr) = match reading.phase {
                    Ready => (c"Tap to start", c"Place on lower ribs, screen facing out.\nTap to follow three spoken breaths."),
                    Settle => (c"Get ready to breathe in", c"Let the board settle. Inhale on the cue."),
                    LearnIn(_) => (c"Breathe in", c""),
                    LearnOut(_) => (c"Breathe out", c""),
                    Inhaling => (c"Inhaling", c"Tap to recalibrate."),
                    Exhaling => (c"Exhaling", c"Tap to recalibrate."),
                    Still => (c"No clear movement", c"Breathe normally. Tap to recalibrate."),
                    Weak(issue) => (c"Try calibration again", match issue {
                        CalibrationIssue::TooSmall => c"Little movement detected.\nSecure Mosaic on your ribs and tap.",
                        CalibrationIssue::IncompleteReturn => c"Exhale movement was unclear.\nKeep Mosaic in place and tap to retry.",
                        CalibrationIssue::DirectionChanged => c"Movement changed direction.\nCheck the placement and tap to retry.",
                    }),
                    Moved => (
                        c"Movement interrupted",
                        c"Settle the board on your chest.\nTap to recalibrate.",
                    ),
                    Offline => (c"Sensor unavailable", c"No accelerometer readings."),
                };
                lv_label_set_text(self.title, title.as_ptr());
                if let LearnIn(n) | LearnOut(n) = reading.phase {
                    lv_label_set_text_fmt(
                        self.hint,
                        c"Calibration breath %d of %d".as_ptr(),
                        i32::from(n),
                        i32::from(BREATHS),
                    );
                } else {
                    lv_label_set_text(self.hint, hint.as_ptr());
                }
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

unsafe extern "C" fn record(event: Widget) {
    // The surrounding screen interprets a tap as a request to recalibrate.
    unsafe { lv_event_stop_bubbling(event) };
    let view = unsafe { &*lv_event_get_user_data(event).cast::<BreathingScreen>() };
    let mut active = view.recording.borrow_mut();
    if let Some((session, _)) = active.as_ref().filter(|(s, _)| s.active()) {
        view.show_qr(session);
        return;
    }
    let Some(trace) = Recording::new() else {
        set(view.record_status, "Insufficient memory for recording.");
        return;
    };
    let session = pairing::start_live(move |request, session| {
        let response = with_display_lock(|| {
            let mut active = view.recording.borrow_mut();
            let (current, trace) = active
                .as_mut()
                .filter(|(s, _)| ptr::eq(s.as_ref(), session))
                .ok_or("Session closed. Start again on Mosaic.")?;
            if !current.active() {
                return Err("Session expired. Start again on Mosaic.");
            }
            let shown = view.shown.get().unwrap_or_default();
            let body = match request {
                pairing::Request::Readings => return Ok(Response::Readings(trace.live(shown))),
                pairing::Request::Page => return Ok(Response::Page(trace.page(shown.phase))),
                pairing::Request::Submit(body) => body,
            };
            let response = trace.submit(shown.phase, unsafe { lv_tick_get() }, body)?;
            if matches!(response, Response::Reset) {
                session.renew();
                view.detector.replace(Breathing::default());
                unsafe { dashboard_set_visible(view.qr_panel, false) };
                view.render(if view.available.get() {
                    Reading::default()
                } else {
                    offline()
                });
            }
            if matches!(response, Response::Calibrate) {
                unsafe { dashboard_set_visible(view.qr_panel, false) };
                let reading = view.detector.borrow_mut().tap();
                view.render(reading);
            }
            Ok(response)
        })
        .ok_or("Display busy. Try again.")??;
        Ok(response.submission())
    });
    if let Some(session) = session {
        view.show_qr(&session);
        *active = Some((session, trace));
    } else {
        set(view.record_status, "Connect Mosaic to Wi-Fi and try again.");
    }
}

unsafe extern "C" fn close_qr(event: Widget) {
    unsafe {
        lv_event_stop_bubbling(event);
        let view = &*lv_event_get_user_data(event).cast::<BreathingScreen>();
        dashboard_set_visible(view.qr_panel, false);
    }
}

unsafe extern "C" fn leave(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<BreathingScreen>() };
    if let Some((session, _)) = view.recording.borrow_mut().take() {
        session.closed.store(true, Ordering::Release);
    }
    audio::announce(None, None);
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
