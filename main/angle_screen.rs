use crate::{
    angle_game::{AngleGame, Reading, TARGETS},
    dashboard::{
        Widget, dashboard_group, dashboard_label, dashboard_round_rect, dashboard_set_visible,
        dashboard_stroke, dashboard_style_home,
    },
    heart_rate::HeartRateScreen,
    lvgl::*,
};
use alloc::boxed::Box;
use core::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char},
    ptr,
};

const PAPER: u32 = 0xfafbf8;
const INK: u32 = 0x18202d;
const MUTED: u32 = 0x505c6e;
const BLUE: u32 = 0x355be6;
const ORANGE: u32 = 0xd35424;

// LVGL's lv_color_t is BGR888, independently of the display's pixel format.
#[repr(C)]
struct Color {
    blue: u8,
    green: u8,
    red: u8,
}

unsafe extern "C" {
    fn lv_arc_create(parent: Widget) -> Widget;
    fn lv_arc_set_bg_angles(arc: Widget, start: i32, end: i32);
    fn lv_arc_set_angles(arc: Widget, start: i32, end: i32);
    fn lv_arc_set_rotation(arc: Widget, degrees: i32);
    fn lv_obj_remove_style_all(obj: Widget);
    fn lv_obj_set_style_arc_width(obj: Widget, width: i32, selector: u32);
    fn lv_obj_set_style_arc_color(obj: Widget, color: Color, selector: u32);
    fn lv_color_hex(rgb: u32) -> Color;
    fn lv_obj_set_style_text_align(obj: Widget, align: u32, selector: u32);
    fn lv_label_set_text_fmt(label: Widget, fmt: *const c_char, ...);
    fn lv_event_get_layer(event: Widget) -> Widget;
    fn lv_obj_invalidate(obj: Widget) -> u32;
    fn lv_display_trigger_activity(display: Widget);
}

pub(super) struct AngleScreen {
    pub screen: Widget,
    face: Widget,
    heart_rate: &'static HeartRateScreen,
    origin: Cell<Widget>,
    horizon: Widget,
    drawing: Widget,
    counter: Widget,
    target: Widget,
    live: Widget,
    hint: Widget,
    game: RefCell<AngleGame>,
    shown: Cell<Option<(usize, Reading)>>,
    available: Cell<bool>,
}

impl AngleScreen {
    pub unsafe fn new(face: Widget) -> &'static Self {
        unsafe {
            let screen = screen();
            dashboard_style_home(screen, PAPER, INK);
            let centered = |y, size, color| {
                let label = dashboard_label(screen, 12, y, 456, size, color, false);
                lv_obj_set_style_text_align(label, 2, 0);
                label
            };
            let title = dashboard_label(screen, 28, 25, 270, 20, INK, false);
            lv_label_set_text(title, c"Angle match".as_ptr());
            let counter = dashboard_label(screen, 316, 27, 136, 14, MUTED, true);
            let target = centered(66, 32, INK);
            let horizon = lv_arc_create(screen);
            lv_obj_remove_style_all(horizon);
            const CLICKABLE: u32 = 1 << 1;
            lv_obj_remove_flag(horizon, CLICKABLE);
            lv_obj_set_pos(horizon, 110, 113);
            lv_obj_set_size(horizon, 260, 260);
            lv_arc_set_bg_angles(horizon, 0, 180);
            lv_arc_set_angles(horizon, 0, 0);
            lv_obj_set_style_arc_width(horizon, 130, 0);
            let drawing = dashboard_group(screen, 0, 110, 480, 272);
            let live = centered(223, 32, INK);
            let hint = centered(390, 20, INK);
            let nav = centered(439, 14, MUTED);
            lv_label_set_text(
                nav,
                c"Swipe right to return  /  Left for Heart rate".as_ptr(),
            );
            let view = Box::leak(Box::new(Self {
                screen,
                face,
                heart_rate: HeartRateScreen::new(face, screen),
                origin: Cell::new(face),
                horizon,
                drawing,
                counter,
                target,
                live,
                hint,
                game: RefCell::default(),
                shown: Cell::new(None),
                available: Cell::new(true),
            }));
            let data = ptr::from_ref(view).cast_mut().cast();
            lv_obj_add_event_cb(drawing, draw, DRAW_MAIN_END, data);
            lv_obj_add_event_cb(screen, navigate, GESTURE, data);
            lv_obj_add_event_cb(screen, replay, CLICKED, data);
            lv_obj_add_event_cb(screen, loaded, SCREEN_LOADED, data);
            view
        }
    }

    pub fn open(&self) {
        self.origin.set(unsafe { lv_screen_active() });
        self.game.replace(AngleGame::default());
        unsafe { lv_screen_load(self.screen) };
    }

    pub fn sample(&self, now: u32, sample: Option<[f32; 3]>) {
        self.available.set(sample.is_some());
        let reading = self.game.borrow_mut().sample(now, sample);
        self.render(reading);
    }

    fn resume(&self) {
        let reading = self.game.borrow_mut().resume(self.available.get());
        self.render(reading);
    }

    fn render(&self, reading: Reading) {
        let round = self.game.borrow().round;
        let old = self.shown.replace(Some((round, reading)));
        if old == Some((round, reading)) {
            return;
        }
        unsafe {
            if old.map(|(r, _)| r) != Some(round) {
                lv_label_set_text_fmt(
                    self.counter,
                    c"%d / %d".as_ptr(),
                    round as i32 + 1,
                    TARGETS.len() as i32,
                );
                lv_label_set_text_fmt(
                    self.target,
                    c"Match %d°".as_ptr(),
                    i32::from(TARGETS[round]),
                );
            }
            let angle = reading.angle(round);
            if old.is_none() || old.and_then(|(r, v)| v.angle(r)) != angle {
                dashboard_set_visible(self.horizon, angle.is_some());
                if let Some(value) = angle {
                    lv_arc_set_rotation(self.horizon, (360 - i32::from(value)) % 360);
                    lv_label_set_text_fmt(self.live, c"%d°".as_ptr(), i32::from(value));
                } else {
                    lv_label_set_text(self.live, c"--".as_ptr());
                }
            }
            if old.map(|(_, v)| v.color()) != Some(reading.color()) {
                lv_obj_set_style_arc_color(self.horizon, lv_color_hex(reading.color()), 0);
            }
            let message = reading.hint(round);
            if old.map(|(r, v)| v.hint(r)) != Some(message) {
                lv_label_set_text(self.hint, message.as_ptr());
            }
            lv_obj_invalidate(self.drawing);
        }
    }
}

impl Reading {
    fn angle(self, round: usize) -> Option<i16> {
        match self {
            Self::Aiming(v) | Self::Holding(v, _) => Some(v),
            Self::Matched => Some(TARGETS[round]),
            _ => None,
        }
    }

    fn color(self) -> u32 {
        match self {
            Self::Aiming(_) => BLUE,
            Self::Holding(..) | Self::Matched => ORANGE,
            _ => MUTED,
        }
    }

    fn hint(self, round: usize) -> &'static CStr {
        match self {
            Self::Offline => c"Sensor unavailable",
            Self::Upright => c"Hold Mosaic upright, facing you",
            Self::Aiming(_) => c"Tilt to line up with the two dots",
            Self::Holding(..) => c"Hold steady",
            Self::Matched if round + 1 == TARGETS.len() => c"All three matched! Tap to play again",
            Self::Matched => c"Matched!",
        }
    }
}

unsafe extern "C" fn loaded(event: Widget) {
    unsafe { &*lv_event_get_user_data(event).cast::<AngleScreen>() }.resume();
}

unsafe extern "C" fn navigate(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<AngleScreen>();
        if take_swipe(LEFT) {
            lv_screen_load(view.heart_rate.screen);
        } else if let Some(target) = back_swipe_target(RIGHT, view.origin.get(), view.face) {
            lv_display_trigger_activity(ptr::null_mut());
            lv_screen_load(target);
        }
    }
}

unsafe extern "C" fn replay(event: Widget) {
    let view = unsafe { &*lv_event_get_user_data(event).cast::<AngleScreen>() };
    if view.game.borrow().finished() {
        view.game.replace(AngleGame::default());
        view.resume();
    }
}

unsafe extern "C" fn draw(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<AngleScreen>();
        let Some((round, reading)) = view.shown.get() else {
            return;
        };
        let layer = lv_event_get_layer(event);
        let (cx, cy) = (240, 243);
        // The horizon rotates opposite to the board, staying level in the user's view.
        let offset = |degrees: i16, radius: f32| {
            let radians = f32::from(degrees).to_radians();
            let (sin, cos) = libm::sincosf(radians);
            ((cos * radius) as i32, (-sin * radius) as i32)
        };
        let target = TARGETS[round];
        let (dx, dy) = offset(target, 145.0);
        for side in [-1, 1] {
            let (x, y) = (cx + side * dx, cy + side * dy);
            dashboard_round_rect(layer, x - 6, y - 6, 13, 13, 7, INK);
        }
        let color = reading.color();
        if let Some(angle) = reading.angle(round) {
            let (dx, dy) = offset(angle, 130.0);
            dashboard_stroke(layer, cx - dx, cy - dy, cx + dx, cy + dy, 5, color);
        }
        dashboard_round_rect(layer, cx - 49, cy - 49, 98, 98, 49, color);
        dashboard_round_rect(layer, cx - 45, cy - 45, 90, 90, 45, PAPER);
        let progress = match reading {
            Reading::Holding(_, tenths) => Some(tenths),
            Reading::Matched => Some(10),
            _ => None,
        };
        if let Some(progress) = progress {
            dashboard_round_rect(layer, 180, 379, 120, 4, 2, 0xe7ded7);
            if progress > 0 {
                dashboard_round_rect(layer, 180, 379, 12 * i32::from(progress), 4, 2, color);
            }
        }
    }
}
