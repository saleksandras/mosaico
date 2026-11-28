// LVGL 9.5 ABI (dependencies.lock). Called with the display lock held.
use crate::dashboard::Widget;
use core::ffi::{c_char, c_uint};
pub(super) const CLICKED: c_uint = 10;
pub(super) const SCROLLABLE: c_uint = 1 << 4;
pub(super) type Callback = unsafe extern "C" fn(Widget);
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
}
