use crate::{
    ai_button,
    dashboard::{Widget, dashboard_round_rect, dashboard_stroke, dashboard_style_home},
};
use alloc::boxed::Box;
use core::{
    cell::Cell,
    ffi::{c_char, c_int, c_uint},
    ptr,
};

const IDLE_MS: u32 = 30_000;
const BUTTON_POLL_MS: u32 = 40;
const LISTEN_MIN_MS: u32 = 800;
const WAVE_FRAME_MS: u32 = 140;
const WAVE_HEIGHTS: [i32; 6] = [10, 18, 32, 38, 24, 14];
const BACKGROUND: u32 = 0x160f1b;
const LIGHT: u32 = 0xedf7ff;
// Draw the dim outer edge first, then the lavender rim and the bright core.
const GLOW: [(i32, u32); 3] = [(5, 0x2c2841), (2, 0x797eaf), (0, LIGHT)];

#[derive(Clone, Copy)]
enum Expression {
    Wink,
    Smile,
    Blink,
    Curious,
    Surprised,
    Listening(usize),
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

// LVGL 9.5 ABI, pinned in dependencies.lock.
const LV_EVENT_CLICKED: c_uint = 10;
const LV_EVENT_DRAW_MAIN_END: c_uint = 30;
const LV_OBJ_FLAG_SCROLLABLE: c_uint = 1 << 4;

#[repr(C)]
struct Area {
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}

// Bounds of every pose, including the glow, on the fixed 480 × 480 screen.
const FEATURES: Area = Area {
    x1: 117,
    y1: 140,
    x2: 373,
    y2: 324,
};
const MOUTH: Area = Area {
    x1: 185,
    y1: 265,
    x2: 295,
    y2: 324,
};

type Callback = unsafe extern "C" fn(Widget);
unsafe extern "C" {
    fn printf(format: *const c_char, ...) -> c_int;
    fn lv_obj_create(parent: Widget) -> Widget;
    fn lv_obj_remove_flag(obj: Widget, flags: c_uint);
    fn lv_obj_add_event_cb(obj: Widget, cb: Callback, event: c_uint, data: Widget) -> Widget;
    fn lv_event_get_user_data(event: Widget) -> Widget;
    fn lv_event_get_layer(event: Widget) -> Widget;
    fn lv_obj_invalidate_area(obj: Widget, area: *const Area) -> c_uint;
    fn lv_obj_get_screen(obj: Widget) -> Widget;
    fn lv_obj_get_parent(obj: Widget) -> Widget;
    fn lv_obj_get_scroll_y(obj: Widget) -> i32;
    fn lv_screen_active() -> Widget;
    fn lv_screen_load(screen: Widget);
    fn lv_display_get_inactive_time(display: Widget) -> u32;
    fn lv_display_trigger_activity(display: Widget);
    fn lv_timer_create(cb: Callback, period: u32, data: Widget) -> Widget;
    fn lv_timer_set_period(timer: Widget, period: u32);
    fn lv_timer_get_user_data(timer: Widget) -> Widget;
    fn lv_tick_get() -> u32;
}

#[derive(Clone, Copy)]
struct ListeningPose {
    started: u32,
    previous_screen: Widget,
    phase: usize,
}

struct Face {
    screen: Widget,
    dashboard: Widget,
    pages: Widget,
    frame: Cell<usize>,
    listening: Cell<Option<ListeningPose>>,
}

// Called once under the display lock. Both screens and the callbacks live for
// the life of the display, independently of the weather worker.
pub(super) unsafe fn install(home_tile: Widget) {
    unsafe {
        let screen = lv_obj_create(ptr::null_mut());
        lv_obj_remove_flag(screen, LV_OBJ_FLAG_SCROLLABLE);
        dashboard_style_home(screen, BACKGROUND, LIGHT);
        let dashboard = lv_obj_get_screen(home_tile);
        let face = Box::into_raw(Box::new(Face {
            screen,
            dashboard,
            pages: lv_obj_get_parent(home_tile),
            frame: Cell::new(0),
            listening: Cell::new(None),
        }))
        .cast();
        lv_obj_add_event_cb(screen, draw, LV_EVENT_DRAW_MAIN_END, face);
        lv_obj_add_event_cb(screen, open_dashboard, LV_EVENT_CLICKED, face);
        lv_timer_create(tick, FRAMES[0].1, face);
        match ai_button::install() {
            Ok(()) => {
                lv_timer_create(read_button, BUTTON_POLL_MS, face);
            }
            Err(status) => {
                printf(c"mosaic: AI button setup failed (%d)\n".as_ptr(), status);
            }
        }
        lv_screen_load(screen);
    }
}

unsafe extern "C" fn open_dashboard(event: Widget) {
    unsafe {
        let face = &*lv_event_get_user_data(event).cast::<Face>();
        face.listening.set(None);
        lv_display_trigger_activity(ptr::null_mut());
        lv_screen_load(face.dashboard);
    }
}

unsafe extern "C" fn read_button(timer: Widget) {
    let input = ai_button::read();
    unsafe {
        let face = &*lv_timer_get_user_data(timer).cast::<Face>();
        if input.pressed {
            let active = lv_screen_active();
            if active != face.screen
                && (active != face.dashboard || lv_obj_get_scroll_y(face.pages) != 0)
            {
                return;
            }
            let previous_screen = face
                .listening
                .get()
                .map_or(active, |pose| pose.previous_screen);
            face.listening.set(Some(ListeningPose {
                started: lv_tick_get(),
                previous_screen,
                phase: 0,
            }));
            if active != face.screen {
                lv_screen_load(face.screen);
            } else {
                lv_obj_invalidate_area(face.screen, &FEATURES);
            }
            return;
        }
        let Some(mut pose) = face.listening.get() else {
            return;
        };
        let elapsed = lv_tick_get().wrapping_sub(pose.started);
        if !input.held && elapsed >= LISTEN_MIN_MS {
            face.listening.set(None);
            if pose.previous_screen == face.dashboard {
                lv_display_trigger_activity(ptr::null_mut());
                lv_screen_load(face.dashboard);
            } else {
                lv_obj_invalidate_area(face.screen, &FEATURES);
            }
            return;
        }
        let phase = (elapsed / WAVE_FRAME_MS) as usize % WAVE_HEIGHTS.len();
        if pose.phase != phase {
            pose.phase = phase;
            face.listening.set(Some(pose));
            lv_obj_invalidate_area(face.screen, &MOUTH);
        }
    }
}

unsafe extern "C" fn tick(timer: Widget) {
    unsafe {
        let face = &*lv_timer_get_user_data(timer).cast::<Face>();
        if face.listening.get().is_some() {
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

fn capsule(layer: Widget, cx: i32, cy: i32, width: i32, height: i32) {
    for (edge, color) in GLOW {
        let w = width + 2 * edge;
        let h = height + 2 * edge;
        unsafe { dashboard_round_rect(layer, cx - w / 2, cy - h / 2, w, h, w.min(h) / 2, color) }
    }
}

fn smile(layer: Widget, cx: i32, bottom: i32, depth: i32) {
    let point = |i: i32| (cx + i * 10, bottom - depth * i * i / 16);
    for (edge, color) in GLOW {
        for i in -4..4 {
            let (x1, y1) = point(i);
            let (x2, y2) = point(i + 1);
            unsafe { dashboard_stroke(layer, x1, y1, x2, y2, 10 + 2 * edge, color) }
        }
    }
}

unsafe extern "C" fn draw(event: Widget) {
    let face = unsafe { &*lv_event_get_user_data(event).cast::<Face>() };
    let layer = unsafe { lv_event_get_layer(event) };
    let expression = face
        .listening
        .get()
        .map_or(FRAMES[face.frame.get()].0, |pose| Listening(pose.phase));
    let (gaze, left_height, right_height, right_lift) = match expression {
        Wink => (0, 76, 14, 0),
        Smile => (0, 72, 72, 0),
        Blink => (0, 12, 12, 0),
        Curious => (14, 52, 73, 11),
        Surprised => (0, 82, 82, 0),
        Listening(_) => (7, 78, 84, 7),
    };
    capsule(layer, 160 + gaze, 202, 54, left_height);
    capsule(layer, 320 + gaze, 202 - right_lift, 54, right_height);
    match expression {
        Listening(phase) => {
            for i in 0..5 {
                let height = WAVE_HEIGHTS[(phase + i) % WAVE_HEIGHTS.len()];
                capsule(layer, 204 + 18 * i as i32, 293, 8, height);
            }
        }
        Surprised => {
            capsule(layer, 240, 294, 28, 34);
            unsafe { dashboard_round_rect(layer, 234, 285, 12, 18, 6, BACKGROUND) };
        }
        Curious => smile(layer, 249, 292, 11),
        _ => smile(layer, 240, 299, 17),
    }
}
