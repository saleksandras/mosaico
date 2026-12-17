use crate::{
    ai_button,
    angle_screen::AngleScreen,
    calendar::{Event, ReminderChange, Reminders, clock_time},
    camera_screen::CameraScreen,
    dashboard::{Widget, dashboard_round_rect, dashboard_stroke, dashboard_style_home},
    lvgl::*,
    motion::{self, Motion, Pose, Reaction},
    server_settings,
    voice::{Outcome, Request, Session},
};
use alloc::{boxed::Box, ffi::CString, format, sync::Arc};
use chrono::NaiveDateTime;
use core::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char, c_int, c_uint},
    ptr,
};

const IDLE_MS: u32 = 30_000;
const INPUT_POLL_MS: u32 = 40;
const DOUBLE_TAP_MS: u32 = 350;
const TAP_RADIUS_PX: i32 = 36;
const COFFEE_MS: u32 = 2_200;
const CUP_TRAVEL_MS: u32 = 480;
const SHORT_TAP_POSE_MS: u32 = 800;
const BLACK: u32 = 0x000000;
const WHITE: u32 = 0xffffff;

#[derive(Clone, Copy)]
enum Expression {
    Wink,
    Smile,
    Blink,
    Curious,
    Surprised,
    Greeting,
    Dizzy(u8),
    Listening([u32; 5]),
}

use Expression::*;
const FRAMES: &[(Expression, u32)] = &[
    (Wink, 1_600),
    (Smile, 3_800),
    (Blink, 150),
    (Smile, 2_100),
    (Curious, 3_200),
    (Surprised, 1_600),
    (Smile, 4_100),
    (Blink, 150),
];

// Bounds of the animated features on the fixed 480 × 480 screen.
const FEATURES: Area = Area {
    x1: 96,
    y1: 136,
    x2: 398,
    y2: 324,
};
const EYES: Area = Area {
    y2: 256,
    ..FEATURES
};
const MOUTH: Area = Area {
    x1: 185,
    y1: 265,
    x2: 295,
    y2: 324,
};
const FACE_AND_CUP: Area = Area {
    y2: 430,
    ..FEATURES
};

#[derive(Clone, Copy)]
struct Tap {
    at: u32,
    point: Point,
}

impl Tap {
    fn pairs_with(self, next: Tap) -> bool {
        let dx = self.point.x - next.point.x;
        let dy = self.point.y - next.point.y;
        next.at.wrapping_sub(self.at) <= DOUBLE_TAP_MS && dx * dx + dy * dy <= TAP_RADIUS_PX.pow(2)
    }
}

unsafe extern "C" {
    fn printf(format: *const c_char, ...) -> c_int;
    fn lv_event_get_layer(event: Widget) -> Widget;
    fn lv_obj_invalidate_area(obj: Widget, area: *const Area) -> c_uint;
    fn lv_obj_get_screen(obj: Widget) -> Widget;
    fn lv_obj_get_parent(obj: Widget) -> Widget;
    fn lv_obj_remove_style_all(obj: Widget);
    fn lv_obj_get_self_height(obj: Widget) -> i32;
    fn lv_obj_set_style_text_line_space(obj: Widget, space: i32, selector: u32);
    fn lv_obj_scroll_to_y(obj: Widget, y: i32, animate: c_uint);
    fn lv_obj_get_scroll_bottom(obj: Widget) -> i32;
    fn lv_obj_set_style_text_align(obj: Widget, align: c_uint, selector: u32);
    fn lv_label_set_long_mode(obj: Widget, mode: c_uint);
    #[cfg(target_os = "none")]
    fn lv_obj_set_style_text_font(obj: Widget, font: Widget, selector: u32);
    #[cfg(target_os = "none")]
    fn lv_tiny_ttf_create_data(data: *const u8, bytes: usize, pixels: i32) -> Widget;
    fn lv_obj_get_scroll_y(obj: Widget) -> i32;
    fn lv_display_get_inactive_time(display: Widget) -> u32;
    fn lv_display_trigger_activity(display: Widget);
    fn lv_timer_create(cb: Callback, period: u32, data: Widget) -> Widget;
    fn lv_timer_set_period(timer: Widget, period: u32);
    fn lv_timer_reset(timer: Widget);
    fn lv_timer_get_user_data(timer: Widget) -> Widget;
    fn lv_tick_get() -> u32;
    fn bsp_display_lock(timeout_ms: i32) -> bool;
    fn bsp_display_unlock();
    fn xTaskCreatePinnedToCore(
        task: extern "C" fn(Widget),
        name: *const c_char,
        stack_bytes: u32,
        arg: Widget,
        priority: u32,
        out: *mut Widget,
        core: c_int,
    ) -> c_int;
    fn vTaskDelete(task: Widget);
    fn usleep(microseconds: u32) -> c_int;
}

pub(crate) struct Face {
    screen: Widget,
    camera: &'static CameraScreen,
    angle: &'static AngleScreen,
    dashboard: Widget,
    pages: Widget,
    frame: Cell<usize>,
    pose: Cell<Pose>,
    panel: Widget,
    message: Widget,
    line_height: i32,
    retry_button: Widget,
    retry_question: RefCell<Option<CString>>,
    pub(crate) flight_slot: Widget,
    reminder_label: Widget,
    reminders: RefCell<Reminders>,
    return_screen: Cell<Option<Widget>>,
    session: RefCell<Option<Arc<Session>>>,
    wave: Cell<Option<[u32; 5]>>,
    press_started: Cell<u32>,
    pending_press: Cell<Option<u32>>,
    touch_started: Cell<Option<u32>>,
    pending_tap: Cell<Option<Tap>>,
    coffee_started: Cell<Option<u32>>,
}

// Called once under the display lock. Both screens and the callbacks live for
// the life of the display, independently of the weather worker.
pub(super) unsafe fn install(home_tile: Widget) -> &'static Face {
    unsafe {
        let screen = lv_obj_create(ptr::null_mut());
        lv_obj_remove_flag(screen, SCROLLABLE);
        dashboard_style_home(screen, BLACK, WHITE);
        let dashboard = lv_obj_get_screen(home_tile);
        let pages = lv_obj_get_parent(home_tile);

        let flight_slot = crate::dashboard::dashboard_group(screen, 22, 422, 436, 56);
        let panel = lv_obj_create(screen);
        lv_obj_remove_style_all(panel);
        lv_obj_set_pos(panel, 28, 319);
        let message = lv_label_create(panel);
        lv_obj_set_width(message, 424);
        lv_obj_set_style_text_line_space(message, 0, 0);
        lv_obj_set_style_text_align(message, 2, 0); // LV_TEXT_ALIGN_CENTER
        let reminder_label = label(screen, 22, 415, 436, "");
        lv_obj_set_style_text_align(reminder_label, 2, 0);
        lv_label_set_long_mode(reminder_label, 1); // dots, up to two lines
        lv_obj_set_size(reminder_label, 436, 62);
        crate::dashboard::dashboard_set_visible(reminder_label, false);
        #[cfg(target_os = "none")]
        {
            static FONT: &[u8] = include_bytes!(env!("MOSAIC_TRANSCRIPT_FONT"));
            let font = lv_tiny_ttf_create_data(FONT.as_ptr(), FONT.len(), 24);
            if !font.is_null() {
                lv_obj_set_style_text_font(message, font, 0);
                lv_obj_set_style_text_font(reminder_label, font, 0);
            }
        }
        // LVGL measures an empty label as one line of the selected font.
        lv_label_set_text(message, c"".as_ptr());
        let line_height = lv_obj_get_self_height(message).max(1);
        lv_obj_set_size(panel, 424, 5 * line_height);
        crate::dashboard::dashboard_set_visible(panel, false);

        let retry_button = server_settings::button(screen, 145, 409, 190, c"Retry answer");
        crate::dashboard::dashboard_set_visible(retry_button, false);
        let face = Box::into_raw(Box::new(Face {
            screen,
            camera: CameraScreen::new(screen),
            angle: AngleScreen::new(screen),
            dashboard,
            pages,
            frame: Cell::new(0),
            pose: Cell::new(Pose::default()),
            panel,
            message,
            line_height,
            retry_button,
            retry_question: RefCell::new(None),
            flight_slot,
            reminder_label,
            reminders: RefCell::default(),
            return_screen: Cell::new(None),
            session: RefCell::new(None),
            wave: Cell::new(None),
            press_started: Cell::new(0),
            pending_press: Cell::new(None),
            touch_started: Cell::new(None),
            pending_tap: Cell::new(None),
            coffee_started: Cell::new(None),
        }))
        .cast();
        lv_obj_add_event_cb(screen, draw, DRAW_MAIN_END, face);
        lv_obj_add_event_cb(screen, touch_down, PRESSED, face);
        lv_obj_add_event_cb(screen, cancel_tap, PRESS_LOST, face);
        lv_obj_add_event_cb(screen, tap_face, CLICKED, face);
        lv_obj_add_event_cb(screen, leave_face, SCREEN_UNLOAD_START, face);
        lv_obj_add_event_cb(screen, navigate, GESTURE, face);
        // The tileview scrolls up to Settings. Home handles left, right, and down.
        const SCROLL_CHAIN_HOR: u32 = 1 << 8;
        const GESTURE_BUBBLE: u32 = 1 << 15;
        lv_obj_remove_flag(home_tile, SCROLL_CHAIN_HOR | GESTURE_BUBBLE);
        lv_obj_add_event_cb(home_tile, navigate, GESTURE, face);
        lv_obj_add_event_cb(panel, dismiss, CLICKED, face);
        lv_obj_add_event_cb(panel, align_message, SCROLL_END, face);
        lv_obj_add_event_cb(retry_button, retry_answer, CLICKED, face);
        let timer = lv_timer_create(tick, FRAMES[0].1, face);
        if !timer.is_null() {
            lv_obj_add_event_cb(screen, resume_animation, SCREEN_LOADED, timer);
        }
        if let Err(status) = ai_button::install() {
            printf(c"mosaic: AI button setup failed (%d)\n".as_ptr(), status);
        }
        lv_timer_create(poll_inputs, INPUT_POLL_MS, face);
        lv_screen_load(screen);
        if xTaskCreatePinnedToCore(
            read_motion,
            c"face_motion".as_ptr(),
            4096,
            face,
            3,
            ptr::null_mut(),
            i32::MAX,
        ) != 1
        {
            printf(c"mosaic: could not start face motion\n".as_ptr());
            (*face.cast::<Face>()).motion_unavailable();
        }
        &*face.cast::<Face>()
    }
}

// The worker owns the BMI270. Only access Face and LVGL while holding the display lock,
// and release it before every potentially blocking I²C transfer.
extern "C" fn read_motion(arg: Widget) {
    if let Err(status) = motion::start() {
        unsafe {
            printf(c"mosaic: BMI270 unavailable (%d)\n".as_ptr(), status);
            if bsp_display_lock(-1) {
                (*arg.cast::<Face>()).motion_unavailable();
                bsp_display_unlock();
            }
            vTaskDelete(ptr::null_mut());
        }
        return;
    }
    let mut tracker = Motion::default();
    let mut sampling = false;
    loop {
        let sample = if sampling { motion::sample() } else { None };
        let failed = sampling && sample.is_none();
        unsafe {
            if bsp_display_lock(15) {
                let face = &*arg.cast::<Face>();
                let active = lv_screen_active();
                let ambient = active == face.screen && face.return_screen.get().is_none();
                let angle = active == face.angle.screen;
                let now = lv_tick_get();
                if angle && sampling {
                    face.angle.sample(now, sample);
                }
                sampling = ambient || angle;
                let pose = if let Some(sample) = sample.filter(|_| ambient) {
                    tracker.update(now, sample)
                } else {
                    tracker = Motion::default();
                    Pose::default()
                };
                let previous = face.pose.replace(pose);
                if previous != pose && ambient {
                    let area = if previous.reaction == pose.reaction {
                        &EYES
                    } else {
                        &FEATURES
                    };
                    lv_obj_invalidate_area(face.screen, area);
                }
                bsp_display_unlock();
            }
            let delay_ms = if failed {
                1000
            } else if sampling {
                40
            } else {
                250
            };
            usleep(delay_ms * 1000);
        }
    }
}

impl Face {
    fn motion_unavailable(&self) {
        self.angle.sample(0, None);
    }

    pub(crate) fn update_reminder<'a>(
        &self,
        now: Option<NaiveDateTime>,
        events: impl Iterator<Item = &'a Event>,
    ) {
        unsafe {
            let active = lv_screen_active();
            let available = self.return_screen.get().is_none()
                && (active == self.screen
                    || (active == self.dashboard && lv_obj_get_scroll_y(self.pages) == 0));
            let mut reminders = self.reminders.borrow_mut();
            let change = reminders.update(now.filter(|_| available), events);
            if change == ReminderChange::Unchanged {
                return;
            }
            let visible = reminders.current.is_some();
            crate::dashboard::dashboard_set_visible(self.reminder_label, visible);
            crate::dashboard::dashboard_set_visible(
                self.flight_slot,
                !visible && self.return_screen.get().is_none(),
            );
            if let Some((event, minutes)) = &reminders.current {
                let caption = if event.title.chars().count() > 20 {
                    format!("In {minutes} min\n{}", event.title)
                } else {
                    format!("{} in {minutes} min", event.title)
                };
                set(self.reminder_label, &caption);
                if change == ReminderChange::New {
                    self.cancel_tap();
                    if active != self.screen {
                        lv_screen_load(self.screen);
                    }
                    let tick = lv_tick_get();
                    // Enter the lowering phase at the mug's current height, or lower a full mug.
                    let remaining = self
                        .coffee_started
                        .get()
                        .map(|start| cup_height(tick.wrapping_sub(start)))
                        .unwrap_or(CUP_TRAVEL_MS);
                    self.coffee_started
                        .set(Some(tick.wrapping_sub(COFFEE_MS - remaining)));
                    lv_obj_invalidate_area(self.screen, &FACE_AND_CUP);
                }
            }
        }
    }

    fn cancel_tap(&self) {
        self.touch_started.set(None);
        self.pending_tap.set(None);
    }

    fn clear_touch(&self) {
        self.cancel_tap();
        if self.coffee_started.take().is_some() {
            unsafe { lv_obj_invalidate_area(self.screen, &FACE_AND_CUP) };
        }
    }

    fn update_touch(&self, now: u32) {
        if self.touch_started.get().is_none()
            && self
                .pending_tap
                .get()
                .is_some_and(|tap| now.wrapping_sub(tap.at) > DOUBLE_TAP_MS)
        {
            self.dismiss();
            return;
        }
        if let Some(start) = self.coffee_started.get() {
            if now.wrapping_sub(start) >= COFFEE_MS {
                self.coffee_started.set(None);
            }
            unsafe { lv_obj_invalidate_area(self.screen, &FACE_AND_CUP) };
        }
    }

    fn message(&self, text: &CStr) {
        unsafe {
            lv_label_set_text(self.message, text.as_ptr());
            lv_obj_scroll_to_y(self.panel, 0, 0);
            crate::dashboard::dashboard_set_visible(self.panel, true);
            crate::dashboard::dashboard_set_visible(self.reminder_label, false);
            crate::dashboard::dashboard_set_visible(self.flight_slot, false);
        }
    }

    fn set_retry(&self, question: Option<CString>) {
        let visible = question.is_some();
        self.retry_question.replace(question);
        unsafe {
            let lines = if visible { 3 } else { 5 };
            lv_obj_set_size(self.panel, 424, lines * self.line_height);
            crate::dashboard::dashboard_set_visible(self.retry_button, visible);
        }
    }

    fn answer_failed(&self, question: CString, reason: &str, partial: &str) {
        let mut text = format!("{reason}\n\n{}", question.to_string_lossy());
        if !partial.is_empty() {
            text.push_str("\n\n");
            text.push_str(partial);
        }
        self.message(&CString::new(text).unwrap());
        self.set_retry(Some(question));
    }

    fn set_wave(&self, wave: Option<[u32; 5]>) {
        let old = self.wave.replace(wave);
        if old != wave {
            let area = if old.is_some() && wave.is_some() {
                &MOUTH
            } else {
                &FEATURES
            };
            unsafe {
                lv_obj_invalidate_area(self.screen, area);
            }
        }
    }

    fn begin(&self, press: u32) {
        let active = unsafe { lv_screen_active() };
        if active != self.screen
            && (active != self.dashboard || unsafe { lv_obj_get_scroll_y(self.pages) } != 0)
        {
            return;
        }
        if self.return_screen.get().is_none() {
            self.clear_touch();
            self.return_screen.set(Some(active));
            if self.pose.replace(Pose::default()) != Pose::default() {
                unsafe { lv_obj_invalidate_area(self.screen, &FEATURES) };
            }
        }
        if active != self.screen {
            unsafe {
                lv_screen_load(self.screen);
            }
        }
        self.set_retry(None);
        self.press_started.set(unsafe { lv_tick_get() });
        if !ai_button::still_held(press) {
            self.short_tap();
            return;
        }
        let session = if crate::settings::voice_enabled() {
            Session::start(Request::Realtime { press })
        } else {
            server_settings::load()
                .ok_or("Set your Mac's address in Settings > Transcription server.")
                .and_then(|server| Session::start(Request::Record { press, server }))
        };
        match session {
            Ok(session) => {
                self.session.replace(Some(session));
                self.set_wave(Some([0; 5]));
                self.message(c"Listening...");
            }
            Err(reason) => {
                self.set_wave(None);
                self.message(&CString::new(reason).unwrap());
            }
        }
    }

    fn short_tap(&self) {
        self.set_wave(Some([0; 5]));
        self.message(c"Hold AI while speaking.");
    }

    fn dismiss(&self) {
        self.pending_press.set(None);
        self.clear_touch();
        self.set_retry(None);
        if let Some(session) = self.session.take() {
            session.cancel();
        }
        self.set_wave(None);
        unsafe {
            crate::dashboard::dashboard_set_visible(self.panel, false);
            let reminder_visible = self.reminders.borrow().current.is_some();
            crate::dashboard::dashboard_set_visible(self.reminder_label, reminder_visible);
            crate::dashboard::dashboard_set_visible(self.flight_slot, !reminder_visible);
            lv_display_trigger_activity(ptr::null_mut());
            let target = self.return_screen.take().unwrap_or(self.dashboard);
            if target != lv_screen_active() {
                lv_screen_load(target);
            }
        }
    }
}

unsafe extern "C" fn align_message(event: Widget) {
    unsafe {
        let face = &*lv_event_get_user_data(event).cast::<Face>();
        let offset = lv_obj_get_scroll_y(face.panel);
        // Let LVGL finish its elastic return when the swipe went past either end.
        if offset <= 0 || lv_obj_get_scroll_bottom(face.panel) < 0 {
            return;
        }
        let height = face.line_height;
        let nearest = (offset + height / 2) / height * height;
        if nearest != offset {
            lv_obj_scroll_to_y(face.panel, nearest, 0);
        }
    }
}

unsafe extern "C" fn retry_answer(event: Widget) {
    let face = unsafe { &*lv_event_get_user_data(event).cast::<Face>() };
    let Some(question) = face.retry_question.take() else {
        return;
    };
    match Session::start(Request::Retry(question.clone())) {
        Ok(session) => {
            face.set_retry(None);
            face.session.replace(Some(session));
            face.message(c"Thinking...");
        }
        Err(reason) => face.answer_failed(question, reason, ""),
    }
}

unsafe extern "C" fn touch_down(event: Widget) {
    let face = unsafe { &*lv_event_get_user_data(event).cast::<Face>() };
    face.touch_started.set(Some(unsafe { lv_tick_get() }));
}

unsafe extern "C" fn cancel_tap(event: Widget) {
    unsafe { &*lv_event_get_user_data(event).cast::<Face>() }.cancel_tap();
}

unsafe extern "C" fn tap_face(event: Widget) {
    unsafe {
        let face = &*lv_event_get_user_data(event).cast::<Face>();
        let now = lv_tick_get();
        let pressed = face.touch_started.take();
        if face.return_screen.get().is_some() {
            face.dismiss();
            return;
        }
        let Some(pressed) = pressed else { return };
        if let Some(event) = face.reminders.borrow_mut().open() {
            face.clear_touch();
            face.return_screen.set(Some(face.screen));
            let details = format!("{}\n{}", clock_time(event.start), event.title);
            face.message(&CString::new(details).unwrap());
            return;
        }
        if now.wrapping_sub(pressed) > DOUBLE_TAP_MS {
            face.dismiss();
            return;
        }
        let mut point = Point::default();
        lv_indev_get_point(lv_indev_active(), &mut point);
        let tap = Tap { at: now, point };
        match face.pending_tap.take() {
            None => face.pending_tap.set(Some(tap)),
            Some(first) if first.pairs_with(tap) => {
                face.coffee_started.set(Some(now));
                lv_obj_invalidate_area(face.screen, &FACE_AND_CUP);
            }
            Some(_) => face.dismiss(),
        }
    }
}

unsafe extern "C" fn leave_face(event: Widget) {
    unsafe { &*lv_event_get_user_data(event).cast::<Face>() }.clear_touch();
}

unsafe extern "C" fn dismiss(event: Widget) {
    let face = unsafe { &*lv_event_get_user_data(event).cast::<Face>() };
    face.dismiss();
}

unsafe extern "C" fn navigate(event: Widget) {
    unsafe {
        let face = &*lv_event_get_user_data(event).cast::<Face>();
        if face.return_screen.get().is_some() {
            return;
        }
        face.cancel_tap();
        if take_swipe(RIGHT) {
            face.camera.open();
        } else if take_swipe(LEFT) {
            face.angle.open();
        } else if take_swipe(DOWN) && lv_screen_active() != face.screen {
            lv_screen_load(face.screen);
        }
    }
}

// The same timer can be waiting for the dashboard's 30-second idle timeout.
unsafe extern "C" fn resume_animation(event: Widget) {
    unsafe {
        let timer = lv_event_get_user_data(event);
        let face = &*lv_timer_get_user_data(timer).cast::<Face>();
        lv_timer_set_period(timer, FRAMES[face.frame.get()].1);
        lv_timer_reset(timer);
    }
}

fn voice_update(outcome: Option<Outcome>, interrupted: bool) -> (bool, Option<Outcome>) {
    let finished = matches!(&outcome, Some(result) if !matches!(result, Outcome::Progress(_)));
    (finished, if interrupted { None } else { outcome })
}

unsafe extern "C" fn poll_inputs(timer: Widget) {
    let face = unsafe { &*lv_timer_get_user_data(timer).cast::<Face>() };
    let input = ai_button::read();
    // All widgets stay on the LVGL task, including progressive answer updates.
    let session = face.session.borrow().clone();
    if let Some(session) = session {
        let speaking = session.speaking.load(core::sync::atomic::Ordering::Acquire);
        if input.pressed && session.realtime && speaking {
            session.cancel();
            face.pending_press.set(Some(input.id));
        }
        let interrupted = face.pending_press.get().is_some();
        let (finished, outcome) = voice_update(session.take_result(), interrupted);
        if finished {
            face.session.take();
        }
        // Ignore late captions and cancellation messages from the old turn.
        // Its final result signals that the audio worker is free again.
        if interrupted {
            face.set_wave(None);
        } else if let Some(outcome) = outcome {
            match outcome {
                Outcome::ShortTap => face.short_tap(),
                Outcome::Progress(text) | Outcome::Message(text) => {
                    if !speaking || face.session.borrow().is_none() {
                        face.set_wave(None);
                    }
                    // The panel is already visible. Keep its scroll position as words arrive.
                    unsafe {
                        lv_label_set_text(face.message, text.as_ptr());
                    }
                }
                Outcome::AnswerFailed {
                    question,
                    reason,
                    partial,
                } => {
                    face.set_wave(None);
                    face.answer_failed(question, reason, &partial);
                }
            }
        } else if session
            .transcribing
            .load(core::sync::atomic::Ordering::Acquire)
            && face.wave.get().is_some()
        {
            face.set_wave(None);
            face.message(c"Transcribing...");
        }
        if !interrupted && !finished && (speaking || face.wave.get().is_some()) {
            let mut wave = face.wave.get().unwrap_or_default();
            wave.rotate_left(1);
            wave[4] = session.level.load(core::sync::atomic::Ordering::Relaxed);
            face.set_wave(Some(wave));
        }
    }
    if face.session.borrow().is_none() {
        if let Some(press) = face.pending_press.take() {
            face.begin(press);
        } else if input.pressed {
            face.begin(input.id);
        } else if face.wave.get().is_some()
            && unsafe { lv_tick_get() }.wrapping_sub(face.press_started.get()) >= SHORT_TAP_POSE_MS
        {
            face.dismiss();
        }
    }
    face.update_touch(unsafe { lv_tick_get() });
}

unsafe extern "C" fn tick(timer: Widget) {
    unsafe {
        let face = &*lv_timer_get_user_data(timer).cast::<Face>();
        if face.return_screen.get().is_some() {
            return;
        }
        let active = lv_screen_active();
        if active == face.screen {
            face.frame.set((face.frame.get() + 1) % FRAMES.len());
            lv_obj_invalidate_area(face.screen, &FEATURES);
        } else {
            let remaining = IDLE_MS.saturating_sub(lv_display_get_inactive_time(ptr::null_mut()));
            if remaining > 0 {
                lv_timer_set_period(timer, remaining);
                return;
            }
            // Home is the top tile. Settings shares its screen, and the Wi-Fi
            // picker has a separate screen. Both must keep input focus.
            if active != face.dashboard || lv_obj_get_scroll_y(face.pages) != 0 {
                lv_timer_set_period(timer, IDLE_MS);
                return;
            }
            face.frame.set(0);
            lv_screen_load(face.screen);
        }
        lv_timer_set_period(timer, FRAMES[face.frame.get()].1);
    }
}

pub(super) fn capsule(layer: Widget, cx: i32, cy: i32, width: i32, height: i32) {
    unsafe {
        dashboard_round_rect(
            layer,
            cx - width / 2,
            cy - height / 2,
            width,
            height,
            width.min(height) / 2,
            WHITE,
        );
    }
}

pub(super) fn smile(layer: Widget, cx: i32, bottom: i32, depth: i32) {
    let point = |i: i32| (cx + i * 10, bottom - depth * i * i / 16);
    for i in -4..4 {
        let (x1, y1) = point(i);
        let (x2, y2) = point(i + 1);
        unsafe { dashboard_stroke(layer, x1, y1, x2, y2, 10, WHITE) }
    }
}

fn dizzy_eyes(layer: Widget, phase: u8) {
    const ORBIT: [(i32, i32); 8] = [
        (14, 0),
        (10, 10),
        (0, 14),
        (-10, 10),
        (-14, 0),
        (-10, -10),
        (0, -14),
        (10, -10),
    ];
    for (cx, phase_offset) in [(160, 0), (320, 4)] {
        capsule(layer, cx, 202, 64, 64);
        unsafe { dashboard_round_rect(layer, cx - 24, 178, 48, 48, 24, BLACK) };
        let (dx, dy) = ORBIT[(phase as usize + phase_offset) % 8];
        capsule(layer, cx + dx, 202 + dy, 10, 10);
    }
}

fn draw_beanie(layer: Widget) {
    const CROWN: [(i32, i32); 7] = [
        (0, 38),
        (28, 40),
        (53, 47),
        (75, 59),
        (92, 75),
        (103, 93),
        (108, 112),
    ];
    capsule(layer, 240, 27, 28, 28);
    unsafe {
        for side in [-1, 1] {
            for pair in CROWN.windows(2) {
                let (x1, y1) = pair[0];
                let (x2, y2) = pair[1];
                dashboard_stroke(layer, 240 + side * x1, y1, 240 + side * x2, y2, 6, WHITE);
            }
        }
        // A folded cuff with short ribs across the knit.
        dashboard_round_rect(layer, 121, 103, 238, 30, 10, WHITE);
        for x in (140..=340).step_by(20) {
            dashboard_stroke(layer, x, 111, x, 125, 4, BLACK);
        }
    }
}

fn draw_glasses(layer: Widget) {
    unsafe {
        dashboard_stroke(layer, 66, 167, 90, 181, 6, WHITE);
        dashboard_stroke(layer, 390, 181, 414, 167, 6, WHITE);
        dashboard_stroke(layer, 230, 185, 240, 181, 6, WHITE);
        dashboard_stroke(layer, 240, 181, 250, 185, 6, WHITE);
        for cx in [160, 320] {
            dashboard_round_rect(layer, cx - 74, 143, 148, 116, 36, WHITE);
            dashboard_round_rect(layer, cx - 68, 149, 136, 104, 30, BLACK);
        }
    }
}

fn cup_height(elapsed: u32) -> u32 {
    elapsed
        .min(COFFEE_MS.saturating_sub(elapsed))
        .min(CUP_TRAVEL_MS)
}

fn draw_coffee(layer: Widget, elapsed: u32, gaze: i32) {
    // Lift the mug to the mouth, pause for a sip, then lower it again.
    let lift = cup_height(elapsed) as i32;
    let x = 308 - 68 * lift / CUP_TRAVEL_MS as i32;
    let rim = 356 - 62 * lift / CUP_TRAVEL_MS as i32;
    if lift == CUP_TRAVEL_MS as i32 {
        for cx in [160, 320] {
            smile(layer, cx, 197, -12);
        }
        capsule(layer, 240, 290, 18, 14);
    } else {
        for cx in [160, 320] {
            capsule(layer, cx + gaze, 204, 54, 56);
        }
        smile(layer, 240, 302, 24);
    }

    unsafe {
        dashboard_round_rect(layer, x + 28, rim + 9, 39, 31, 14, WHITE);
        dashboard_round_rect(layer, x + 34, rim + 15, 26, 19, 9, BLACK);
        dashboard_round_rect(layer, x - 41, rim, 82, 54, 16, WHITE);
        dashboard_round_rect(layer, x - 34, rim + 5, 68, 8, 4, BLACK);
        for (offset, phase) in [(-14, 0), (8, 220)] {
            let drift = ((elapsed + phase) % 640) as i32;
            let bend = (drift - 320).abs() / 40 - 4;
            let y = rim - 9 - drift / 95;
            let sx = x + offset;
            dashboard_stroke(layer, sx, y, sx + bend, y - 9, 3, WHITE);
            dashboard_stroke(layer, sx + bend, y - 9, sx - 2, y - 18, 3, WHITE);
        }
    }
}

unsafe extern "C" fn draw(event: Widget) {
    let face = unsafe { &*lv_event_get_user_data(event).cast::<Face>() };
    let layer = unsafe { lv_event_get_layer(event) };
    draw_beanie(layer);
    draw_glasses(layer);
    let pose = if face.return_screen.get().is_none() {
        face.pose.get()
    } else {
        Pose::default()
    };
    if let Some(start) = face.coffee_started.get() {
        draw_coffee(
            layer,
            unsafe { lv_tick_get() }.wrapping_sub(start).min(COFFEE_MS),
            pose.gaze_x,
        );
        return;
    }
    let expression = match (face.wave.get(), pose.reaction) {
        (Some(wave), _) => Listening(wave),
        (_, Reaction::Dizzy(phase)) => Dizzy(phase),
        (_, Reaction::PickedUp) => Greeting,
        (_, Reaction::Idle) => FRAMES[face.frame.get()].0,
    };
    let (gaze, left_height, right_height, right_lift) = match expression {
        Wink => (0, 76, 14, 0),
        Smile => (0, 72, 72, 0),
        Blink => (0, 12, 12, 0),
        Curious => (14, 52, 73, 11),
        Surprised => (0, 82, 82, 0),
        Greeting => (0, 86, 86, 4),
        Dizzy(phase) => {
            dizzy_eyes(layer, phase);
            smile(layer, 240, 287, -10);
            return;
        }
        Listening(_) => (7, 78, 84, 7),
    };
    let gaze = gaze + pose.gaze_x;
    capsule(layer, 160 + gaze, 202, 54, left_height);
    capsule(layer, 320 + gaze, 202 - right_lift, 54, right_height);
    match expression {
        Listening(levels) => {
            for (i, level) in levels.iter().enumerate() {
                capsule(layer, 204 + 18 * i as i32, 293, 8, 8 + *level as i32);
            }
        }
        Surprised => {
            capsule(layer, 240, 294, 28, 34);
            unsafe { dashboard_round_rect(layer, 234, 285, 12, 18, 6, BLACK) };
        }
        Curious => smile(layer, 249, 292, 11),
        Greeting => smile(layer, 240, 302, 31),
        _ => smile(layer, 240, 299, 17),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interruption_discards_stale_captions_but_waits_for_worker_exit() {
        let caption = || Some(Outcome::Progress(c"Hello".into()));
        let done = || Some(Outcome::Message(c"Cancelled".into()));
        assert!(matches!(voice_update(None, true), (false, None)));
        assert!(matches!(voice_update(caption(), true), (false, None)));
        assert!(matches!(voice_update(done(), true), (true, None)));
        assert!(matches!(voice_update(caption(), false), (false, Some(_))));
        assert!(matches!(voice_update(done(), false), (true, Some(_))));
    }

    #[test]
    fn coffee_requires_two_quick_taps_near_each_other_even_when_the_clock_wraps() {
        let at = u32::MAX - 100;
        let tap = |ms, x, y| Tap {
            at: at.wrapping_add(ms),
            point: Point { x, y },
        };
        let first = tap(0, 240, 240);
        assert!(first.pairs_with(tap(DOUBLE_TAP_MS, 258, 260)));
        assert!(!first.pairs_with(tap(DOUBLE_TAP_MS + 1, 240, 240)));
        assert!(!first.pairs_with(tap(180, 270, 270)));
    }
}
