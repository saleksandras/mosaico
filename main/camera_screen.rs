use crate::{
    camera::{Camera, Failure, Pixels, SIDE},
    dashboard::{Widget, dashboard_style_home},
    lvgl::*,
};
use alloc::boxed::Box;
use core::{
    cell::Cell,
    ffi::{CStr, c_char, c_int},
    ptr,
    sync::atomic::{
        AtomicU32,
        Ordering::{Acquire, Release},
    },
};

unsafe extern "C" {
    fn lv_canvas_create(parent: Widget) -> Widget;
    fn lv_canvas_set_buffer(canvas: Widget, pixels: Widget, width: i32, height: i32, format: u32);
    fn lv_obj_invalidate(obj: Widget) -> u32;
    fn lv_obj_delete(obj: Widget);
    fn lv_obj_set_style_text_align(obj: Widget, align: u32, selector: u32);
    fn lv_display_trigger_activity(display: Widget);
    fn bsp_display_lock(timeout_ms: i32) -> bool;
    fn bsp_display_unlock();
    fn xTaskCreatePinnedToCore(
        func: extern "C" fn(Widget),
        name: *const c_char,
        stack_bytes: u32,
        arg: Widget,
        priority: u32,
        out: *mut Widget,
        core: c_int,
    ) -> c_int;
    fn xTaskGenericNotify(
        task: Widget,
        index: u32,
        value: u32,
        action: u32,
        previous: *mut u32,
    ) -> c_int;
    fn ulTaskGenericNotifyTake(index: u32, clear: c_int, timeout: u32) -> u32;
    fn vTaskDelay(ticks: u32);
}

// The screen lives for the life of the display. Only the request number is read
// outside the LVGL lock. The camera task owns all access to the capture driver.
pub(super) struct CameraScreen {
    screen: Widget,
    face: Widget,
    status: Widget,
    origin: Cell<Widget>,
    displayed: Cell<Option<(Widget, Pixels)>>,
    task: Cell<Widget>,
    request: AtomicU32, // odd while open, changes even on an immediate close/reopen
}

impl CameraScreen {
    pub unsafe fn new(face: Widget) -> &'static Self {
        unsafe {
            let screen = lv_obj_create(ptr::null_mut());
            lv_obj_remove_flag(screen, SCROLLABLE);
            dashboard_style_home(screen, 0x0a0a0a, 0xffffff);
            let status = lv_label_create(screen);
            lv_obj_set_width(status, 440);
            lv_obj_set_style_text_align(status, 2, 0); // LV_TEXT_ALIGN_CENTER
            lv_obj_center(status);
            let hint = lv_label_create(screen);
            lv_label_set_text(hint, c"Swipe left to go back or down for face".as_ptr());
            lv_obj_set_width(hint, 480);
            lv_obj_set_style_text_align(hint, 2, 0);
            lv_obj_set_pos(hint, 0, 424);
            let view = Box::leak(Box::new(Self {
                screen,
                face,
                status,
                origin: Cell::new(ptr::null_mut()),
                displayed: Cell::new(None),
                task: Cell::new(ptr::null_mut()),
                request: AtomicU32::new(0),
            }));
            lv_obj_add_event_cb(screen, back, GESTURE, ptr::from_ref(view).cast_mut().cast());
            view
        }
    }

    pub unsafe fn open(&'static self) {
        unsafe {
            self.origin.set(lv_screen_active());
            self.request.fetch_add(1, Release);
            self.message(c"Checking for camera...");
            lv_screen_load(self.screen);
            if self.task.get().is_null() {
                let mut task = ptr::null_mut();
                if xTaskCreatePinnedToCore(
                    worker,
                    c"camera".as_ptr(),
                    12_288,
                    ptr::from_ref(self).cast_mut().cast(),
                    3,
                    &mut task,
                    i32::MAX,
                ) != 1
                {
                    self.message(c"Could not start camera preview.");
                    return;
                }
                self.task.set(task);
            }
            // FreeRTOS xTaskNotifyGive: increment the worker's pending request count.
            xTaskGenericNotify(self.task.get(), 0, 0, 2, ptr::null_mut());
        }
    }

    fn message(&self, text: &CStr) {
        unsafe {
            // Delete the canvas before releasing its externally owned pixels.
            if let Some((canvas, _pixels)) = self.displayed.take() {
                lv_obj_delete(canvas);
            }
            lv_label_set_text(self.status, text.as_ptr());
        }
    }

    fn present(&self, pixels: Pixels) -> Option<Pixels> {
        unsafe {
            let (canvas, previous) = match self.displayed.take() {
                Some((canvas, old)) => (canvas, Some(old)),
                None => {
                    let canvas = lv_canvas_create(self.screen);
                    lv_obj_remove_flag(canvas, SCROLLABLE | (1 << 1)); // LV_OBJ_FLAG_CLICKABLE
                    (canvas, None)
                }
            };
            lv_canvas_set_buffer(canvas, pixels.as_ptr(), SIDE as i32, SIDE as i32, 0x12); // RGB565
            lv_obj_invalidate(canvas);
            self.displayed.set(Some((canvas, pixels)));
            previous
        }
    }

    fn stream(&self, camera: &mut Camera, request: u32) -> Result<(), Failure> {
        camera.start()?;
        let mut spare = None;
        let mut misses = 0;
        while self.request.load(Acquire) == request {
            let mut buffer = match spare.take() {
                Some(buffer) => buffer,
                None => Pixels::new()?,
            };
            if !camera.next(&mut buffer)? {
                misses += 1;
                if misses == 3 {
                    return Err(c"Camera signal lost.");
                }
                spare = Some(buffer);
                continue;
            }
            misses = 0;
            with_display(|| {
                if self.request.load(Acquire) == request {
                    spare = self.present(buffer);
                }
            });
            // A fast sensor can always have another frame queued. Let the idle task run.
            unsafe { vTaskDelay(1) };
        }
        Ok(())
    }
}

unsafe extern "C" fn back(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<CameraScreen>();
        if let Some(target) = back_swipe_target(LEFT, view.origin.get(), view.face) {
            view.request.fetch_add(1, Release);
            view.message(c"");
            lv_display_trigger_activity(ptr::null_mut());
            lv_screen_load(target);
        }
    }
}

fn with_display(callback: impl FnOnce()) {
    unsafe {
        if bsp_display_lock(-1) {
            callback();
            bsp_display_unlock();
        }
    }
}

extern "C" fn worker(arg: Widget) {
    let view = unsafe { &*arg.cast::<CameraScreen>() };
    let mut camera = Camera::new();
    let mut last = 0;
    loop {
        unsafe {
            ulTaskGenericNotifyTake(0, 1, u32::MAX);
        }
        let request = view.request.load(Acquire);
        if request % 2 == 0 || request == last {
            continue;
        }
        last = request;
        let result = view.stream(&mut camera, request);
        let cleanup = camera.close();
        if let Err(reason) = cleanup.and(result) {
            with_display(|| {
                if view.request.load(Acquire) == request {
                    view.message(reason);
                }
            });
        }
    }
}
