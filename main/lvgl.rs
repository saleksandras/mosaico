// LVGL 9.5 ABI (dependencies.lock). Called with the display lock held.
use crate::dashboard::Widget;
use core::ffi::{c_char, c_uint};
pub(super) const PRESSED: c_uint = 1;
pub(super) const PRESS_LOST: c_uint = 3;
pub(super) const CLICKED: c_uint = 10;
pub(super) const SCROLL_END: c_uint = 14;
pub(super) const GESTURE: c_uint = 16;
pub(super) const DRAW_MAIN_END: c_uint = 30;
pub(super) const VALUE_CHANGED: c_uint = 35;
pub(super) const DELETE: c_uint = 42;
pub(super) const SCREEN_UNLOAD_START: c_uint = 46;
pub(super) const SCREEN_LOADED: c_uint = 48;
const INVALIDATE_AREA: c_uint = 54;
pub(super) const LEFT: c_uint = 1;
pub(super) const RIGHT: c_uint = 2;
pub(super) const DOWN: c_uint = 8;
pub(super) const SCROLLABLE: c_uint = 1 << 4;
pub(super) const PRESS_LOCK: c_uint = 1 << 13;
pub(super) type Callback = unsafe extern "C" fn(Widget);
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(super) struct Point {
    pub x: i32,
    pub y: i32,
}
#[repr(C)]
pub(super) struct Area {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}
unsafe extern "C" {
    fn lv_obj_get_display(obj: Widget) -> Widget;
    fn lv_display_add_event_cb(display: Widget, cb: Callback, event: c_uint, data: Widget);
    fn lv_event_get_invalidated_area(event: Widget) -> *mut Area;
    pub fn lv_obj_create(parent: Widget) -> Widget;
    pub fn lv_obj_remove_flag(obj: Widget, flags: c_uint);
    pub fn lv_obj_add_event_cb(obj: Widget, cb: Callback, event: c_uint, data: Widget) -> Widget;
    pub fn lv_event_get_user_data(event: Widget) -> Widget;
    pub fn lv_screen_active() -> Widget;
    pub fn lv_screen_load(screen: Widget);
    pub fn lv_obj_set_pos(obj: Widget, x: i32, y: i32);
    pub fn lv_obj_set_size(obj: Widget, width: i32, height: i32);
    pub fn lv_obj_set_width(obj: Widget, width: i32);
    pub fn lv_label_create(parent: Widget) -> Widget;
    pub fn lv_label_set_text(label: Widget, text: *const c_char);
    pub fn lv_obj_center(obj: Widget);
    pub fn lv_indev_active() -> Widget;
    pub fn lv_indev_get_point(indev: Widget, point: *mut Point);
    fn lv_indev_get_gesture_dir(indev: Widget) -> c_uint;
    fn lv_indev_wait_release(indev: Widget);
}

// The Mosaico BSP rounds only X. LVGL also sends INVALIDATE_AREA when sizing
// each strip in its partial draw buffer, so align both axes before it draws.
pub(super) unsafe fn align_display_updates(tile: Widget) {
    unsafe {
        lv_display_add_event_cb(
            lv_obj_get_display(tile),
            align_refresh_area,
            INVALIDATE_AREA,
            ptr::null_mut(),
        );
    }
}

unsafe extern "C" fn align_refresh_area(event: Widget) {
    if let Some(area) = unsafe { lv_event_get_invalidated_area(event).as_mut() } {
        area.align_for_qspi();
    }
}

impl Area {
    fn align_for_qspi(&mut self) {
        // CO5300 windows use inclusive ends on the 480 × 480 panel.
        const LAST: i32 = 480 - 1;
        self.x1 = self.x1.clamp(0, LAST) & !3;
        self.y1 = self.y1.clamp(0, LAST) & !3;
        self.x2 = self.x2.clamp(0, LAST) | 3;
        self.y2 = self.y2.clamp(0, LAST) | 3;
    }
}

pub(super) unsafe fn take_swipe(direction: c_uint) -> bool {
    unsafe {
        let input = lv_indev_active();
        if input.is_null() || lv_indev_get_gesture_dir(input) != direction {
            return false;
        }
        // Consume the release too, especially on the face where a tap opens Home.
        lv_indev_wait_release(input);
        true
    }
}

pub(super) unsafe fn back_swipe_target(
    back: c_uint,
    origin: Widget,
    face: Widget,
) -> Option<Widget> {
    unsafe {
        if take_swipe(DOWN) {
            Some(face)
        } else if take_swipe(back) {
            Some(origin)
        } else {
            None
        }
    }
}

use alloc::ffi::CString;
use core::ptr;
unsafe extern "C" {
    pub fn lv_qrcode_update(obj: Widget, data: *const u8, len: u32) -> u32;
}
pub(crate) fn label(parent: Widget, x: i32, y: i32, w: i32, value: &str) -> Widget {
    unsafe {
        let l = lv_label_create(parent);
        lv_obj_set_pos(l, x, y);
        lv_obj_set_width(l, w);
        set(l, value);
        l
    }
}
pub(crate) fn set(widget: Widget, s: &str) {
    if let Ok(s) = CString::new(s) {
        unsafe {
            lv_label_set_text(widget, s.as_ptr());
        }
    }
}
pub(crate) fn screen() -> Widget {
    unsafe {
        let s = lv_obj_create(ptr::null_mut());
        lv_obj_remove_flag(s, SCROLLABLE);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::Area;

    #[test]
    fn transcript_redraw_covers_all_rows_in_aligned_strips() {
        let mut text = Area {
            x1: 28,
            y1: 319,
            x2: 451,
            y2: 441,
        };
        text.align_for_qspi();
        assert_eq!((text.x1, text.y1, text.x2, text.y2), (28, 316, 451, 443));

        // LVGL tries successively smaller heights until the rounded strip fits.
        let rows = 480 * 8 / (text.x2 - text.x1 + 1);
        let strip = (1..=rows).rev().find(|&height| {
            let mut probe = Area {
                x1: 0,
                y1: 0,
                x2: 0,
                y2: height - 1,
            };
            probe.align_for_qspi();
            probe.y2 + 1 <= rows
        });
        assert_eq!(strip, Some(8));
    }

    #[test]
    fn refresh_rounding_stays_inside_the_panel() {
        let mut area = Area {
            x1: -1,
            y1: 479,
            x2: 0,
            y2: 480,
        };
        area.align_for_qspi();
        assert_eq!((area.x1, area.y1, area.x2, area.y2), (0, 476, 3, 479));
    }
}
