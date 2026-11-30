// LVGL 9.5 ABI (dependencies.lock). Called with the display lock held.
use crate::dashboard::Widget;
use core::ffi::{c_char, c_uint};
pub(super) const PRESSED: c_uint = 1;
pub(super) const PRESS_LOST: c_uint = 3;
pub(super) const CLICKED: c_uint = 10;
pub(super) const GESTURE: c_uint = 16;
pub(super) const DRAW_MAIN_END: c_uint = 30;
pub(super) const VALUE_CHANGED: c_uint = 35;
pub(super) const DELETE: c_uint = 42;
pub(super) const SCREEN_UNLOAD_START: c_uint = 46;
pub(super) const SCREEN_LOADED: c_uint = 48;
pub(super) const LEFT: c_uint = 1;
pub(super) const RIGHT: c_uint = 2;
pub(super) const DOWN: c_uint = 8;
pub(super) const SCROLLABLE: c_uint = 1 << 4;
pub(super) type Callback = unsafe extern "C" fn(Widget);
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(super) struct Point {
    pub x: i32,
    pub y: i32,
}
unsafe extern "C" {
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
