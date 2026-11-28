use core::{
    ffi::{c_int, c_uint, c_void},
    ptr,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

// The pinned BSP exposes one button, BSP_BUTTON_AI, at index zero.
type Button = *mut c_void;
type Callback = extern "C" fn(Button, *mut c_void);
const BUTTON_PRESS_DOWN: c_uint = 0;
const BUTTON_PRESS_UP: c_uint = 1;

unsafe extern "C" {
    fn bsp_iot_button_create(buttons: *mut Button, count: *mut c_int, size: c_int) -> c_int;
    fn iot_button_register_cb(
        button: Button,
        event: c_uint,
        args: *mut c_void,
        cb: Callback,
        data: *mut c_void,
    ) -> c_int;
    fn iot_button_delete(button: Button) -> c_int;
}

// The ESP timer task delivers debounced edges. Latch each press until the LVGL
// task sees it, even if the button was already released between display ticks.
const NEW_PRESS: u32 = 1;
const HELD: u32 = 2;
static BUTTON: AtomicU32 = AtomicU32::new(0);

extern "C" fn press(_: Button, _: *mut c_void) {
    // Upper bits identify this hold even if release and re-press occur during an audio read.
    let _ = BUTTON.fetch_update(Relaxed, Relaxed, |state| {
        Some(state.wrapping_add(4) | NEW_PRESS | HELD)
    });
}

extern "C" fn release(_: Button, _: *mut c_void) {
    BUTTON.fetch_and(!HELD, Relaxed);
}

pub(super) struct Input {
    pub pressed: bool,
    pub id: u32,
}

pub(super) fn still_held(id: u32) -> bool {
    BUTTON.load(Relaxed) & !NEW_PRESS == (id | HELD)
}

pub(super) fn read() -> Input {
    let state = BUTTON.fetch_and(!NEW_PRESS, Relaxed);
    Input {
        pressed: state & NEW_PRESS != 0,
        id: state & !(HELD | NEW_PRESS),
    }
}

pub(super) fn install() -> Result<(), c_int> {
    let mut button = ptr::null_mut();
    unsafe {
        let status = bsp_iot_button_create(&mut button, ptr::null_mut(), 1);
        if status != 0 {
            return Err(status);
        }
        for (event, cb) in [
            (BUTTON_PRESS_UP, release as Callback),
            (BUTTON_PRESS_DOWN, press),
        ] {
            let status =
                iot_button_register_cb(button, event, ptr::null_mut(), cb, ptr::null_mut());
            if status != 0 {
                iot_button_delete(button);
                return Err(status);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_and_repress_end_the_original_capture_even_between_polls() {
        let null = ptr::null_mut();
        press(null, null);
        let first = read();
        assert!(first.pressed && still_held(first.id));
        release(null, null);
        press(null, null);
        assert!(!still_held(first.id));
        let second = read();
        assert!(second.pressed && still_held(second.id));
        release(null, null);
        assert!(!still_held(second.id));
    }
}
