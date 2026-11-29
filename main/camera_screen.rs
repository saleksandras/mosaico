use crate::{
    camera::{Camera, Failure, Pixels, SIDE},
    dashboard::{Widget, dashboard_set_visible, dashboard_style_home},
    lvgl::*,
    photo_store::{Error, Store},
    server_settings::button,
};
use alloc::{boxed::Box, ffi::CString, format};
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
    fn lv_obj_move_to_index(obj: Widget, index: i32);
    fn lv_obj_get_child(obj: Widget, index: i32) -> Widget;
    fn lv_event_get_current_target(event: Widget) -> Widget;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Closed,
    Preview,
    Saving,
    Gallery(Option<usize>), // None opens the newest photo.
    Setup,
    ConfirmErase,
    Formatting,
}

// Widgets, page and buffers are accessed under the LVGL lock. The generation
// lets the worker discard obsolete camera frames and gallery reads after navigation.
pub(super) struct CameraScreen {
    screen: Widget,
    face: Widget,
    status: Widget,
    notice: Widget,
    buttons: [Widget; 3],
    origin: Cell<Widget>,
    displayed: Cell<Option<(Widget, Pixels)>>,
    snapshot: Cell<Option<Pixels>>,
    position: Cell<Option<(usize, usize)>>,
    page: Cell<Page>,
    release_camera: Cell<bool>,
    task: Cell<Widget>,
    generation: AtomicU32,
}

impl CameraScreen {
    pub unsafe fn new(face: Widget) -> &'static Self {
        unsafe {
            let screen = lv_obj_create(ptr::null_mut());
            lv_obj_remove_flag(screen, SCROLLABLE);
            dashboard_style_home(screen, 0x0a0a0a, 0xffffff);
            let status = lv_label_create(screen);
            lv_obj_set_width(status, 430);
            lv_obj_set_style_text_align(status, 2, 0);
            lv_obj_center(status);
            let notice = lv_label_create(screen);
            dashboard_style_home(notice, 0x101010, 0xffffff);
            lv_obj_set_pos(notice, 0, 12);
            lv_obj_set_width(notice, SIDE as i32);
            lv_obj_set_style_text_align(notice, 2, 0);
            let buttons = [12, 170, 328].map(|x| button(screen, x, 410, 140, c""));
            let view = Box::leak(Box::new(Self {
                screen,
                face,
                status,
                notice,
                buttons,
                origin: Cell::new(ptr::null_mut()),
                displayed: Cell::new(None),
                snapshot: Cell::new(None),
                position: Cell::new(None),
                page: Cell::new(Page::Closed),
                release_camera: Cell::new(false),
                task: Cell::new(ptr::null_mut()),
                generation: AtomicU32::new(0),
            }));
            let data = ptr::from_ref(view).cast_mut().cast();
            lv_obj_add_event_cb(screen, gesture, GESTURE, data);
            for b in buttons {
                lv_obj_add_event_cb(b, clicked, CLICKED, data);
            }
            view
        }
    }

    pub unsafe fn open(&'static self) {
        unsafe {
            self.origin.set(lv_screen_active());
            lv_screen_load(self.screen);
            if self.task.get().is_null() {
                let mut task = ptr::null_mut();
                if xTaskCreatePinnedToCore(
                    worker,
                    c"camera".as_ptr(),
                    16_384,
                    ptr::from_ref(self).cast_mut().cast(),
                    3,
                    &mut task,
                    i32::MAX,
                ) == 1
                {
                    self.task.set(task);
                }
            }
            self.go(Page::Preview);
            if self.task.get().is_null() {
                self.status(c"Could not start camera or gallery.");
            }
        }
    }

    fn status(&self, text: &CStr) {
        unsafe {
            lv_label_set_text(self.status, text.as_ptr());
        }
    }

    fn notice(&self, text: &CStr) {
        unsafe {
            lv_label_set_text(self.notice, text.as_ptr());
            dashboard_set_visible(self.notice, !text.is_empty());
        }
    }

    fn controls(&self, titles: [Option<&CStr>; 3]) {
        for (b, title) in self.buttons.into_iter().zip(titles) {
            unsafe {
                if let Some(title) = title {
                    lv_label_set_text(lv_obj_get_child(b, 0), title.as_ptr());
                }
                dashboard_set_visible(b, title.is_some());
            }
        }
    }

    fn take_frame(&self) -> Option<Pixels> {
        self.displayed.take().map(|(canvas, pixels)| {
            unsafe {
                lv_obj_delete(canvas);
            }
            pixels
        })
    }

    fn go(&self, page: Page) {
        self.take_frame();
        self.position.set(None);
        self.notice(c"");
        self.page.set(page);
        let mut controls = [None; 3];
        let message = match page {
            Page::Closed => {
                // Keep an exit pending even if a quick reopen coalesces the
                // worker notifications. Each new visit must probe the slot.
                self.release_camera.set(true);
                c""
            }
            Page::Preview => {
                if !self.task.get().is_null() {
                    controls[0] = Some(c"Gallery");
                }
                c"Checking for camera..."
            }
            Page::Saving => c"Saving photo...",
            Page::Gallery(_) => {
                controls[0] = Some(c"Camera");
                c"Opening gallery..."
            }
            Page::Setup => {
                controls = [Some(c"Cancel"), None, Some(c"Set up")];
                c"Photo storage needs setup."
            }
            Page::ConfirmErase => {
                controls = [Some(c"Cancel"), Some(c"Erase NAND"), None];
                c"Erase all files on the NAND storage to prepare it for photos?"
            }
            Page::Formatting => c"Preparing photo storage...",
        };
        self.controls(controls);
        self.status(message);
        self.generation.fetch_add(1, Release);
        if !self.task.get().is_null() {
            unsafe {
                xTaskGenericNotify(self.task.get(), 0, 0, 2, ptr::null_mut());
            }
        }
    }

    fn present(&self, pixels: Pixels) -> Option<Pixels> {
        unsafe {
            let (canvas, previous) = match self.displayed.take() {
                Some((canvas, old)) => (canvas, Some(old)),
                None => {
                    let canvas = lv_canvas_create(self.screen);
                    lv_obj_remove_flag(canvas, SCROLLABLE | (1 << 1));
                    lv_obj_move_to_index(canvas, 0); // Keep buttons above the image.
                    self.status(c"");
                    if self.page.get() == Page::Preview {
                        self.controls([Some(c"Gallery"), Some(c"Capture"), None]);
                    }
                    (canvas, None)
                }
            };
            lv_canvas_set_buffer(canvas, pixels.as_ptr(), SIDE as i32, SIDE as i32, 0x12);
            lv_obj_invalidate(canvas);
            self.displayed.set(Some((canvas, pixels)));
            previous
        }
    }

    fn stream(&self, camera: &mut Camera, ticket: u32) -> Result<(), Failure> {
        camera.start()?;
        let mut spare = None;
        let mut misses = 0;
        while self.generation.load(Acquire) == ticket {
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
            self.update(ticket, || spare = self.present(buffer));
            unsafe {
                vTaskDelay(1);
            }
        }
        Ok(())
    }

    fn update(&self, ticket: u32, f: impl FnOnce()) {
        with_display(|| {
            if self.generation.load(Acquire) == ticket {
                f();
            }
        });
    }

    fn browse(&self, store: &mut Store, requested: Option<usize>, ticket: u32) {
        let ids = match store.ids() {
            Ok(ids) => ids,
            Err(error) => {
                self.update(ticket, || match error {
                    Error::NeedsFormat => self.go(Page::Setup),
                    Error::Message(text) => self.status(text),
                });
                return;
            }
        };
        let count = ids.len();
        if count == 0 {
            self.update(ticket, || {
                self.status(c"No photos yet. Tap Camera to take one.")
            });
            return;
        }
        let index = requested.unwrap_or(count - 1).min(count - 1);
        let id = ids[index];
        let photo = store.load(id);
        self.update(ticket, || {
            self.position.set(Some((index, count)));
            match photo {
                Ok(pixels) => {
                    self.present(pixels);
                }
                Err(text) => self.status(text),
            }
            self.notice(&CString::new(format!("Photo {} of {count}", index + 1)).unwrap());
            self.controls([
                Some(c"Camera"),
                (index > 0).then_some(c"Older"),
                (index + 1 < count).then_some(c"Newer"),
            ]);
        });
    }

    fn step(&self, older: bool) {
        if let Some((index, count)) = self.position.get() {
            let next = if older {
                index.checked_sub(1)
            } else {
                Some(index + 1).filter(|&i| i < count)
            };
            if let Some(next) = next {
                self.go(Page::Gallery(Some(next)));
            }
        }
    }
}

unsafe extern "C" fn clicked(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<CameraScreen>();
        let target = lv_event_get_current_target(event);
        let Some(slot) = view.buttons.iter().position(|&b| b == target) else {
            return;
        };
        match (view.page.get(), slot) {
            (Page::Preview, 0) => view.go(Page::Gallery(None)),
            (Page::Preview, 1) => {
                if let Some(frame) = view.take_frame() {
                    view.snapshot.set(Some(frame)); // Exact displayed frame; controls are separate LVGL widgets.
                    view.go(Page::Saving);
                } else {
                    view.go(Page::Preview); // Retry after a camera or storage error.
                }
            }
            (Page::Gallery(_), 0) => view.go(Page::Preview),
            (Page::Gallery(_), 1) => view.step(true),
            (Page::Gallery(_), 2) => view.step(false),
            (Page::Setup | Page::ConfirmErase, 0) => {
                view.snapshot.take();
                view.go(Page::Preview);
            }
            (Page::Setup, 2) => view.go(Page::ConfirmErase),
            (Page::ConfirmErase, 1) => view.go(Page::Formatting),
            _ => {}
        }
    }
}

unsafe extern "C" fn gesture(event: Widget) {
    unsafe {
        let view = &*lv_event_get_user_data(event).cast::<CameraScreen>();
        let page = view.page.get();
        if matches!(page, Page::Saving | Page::Formatting) {
            return;
        }
        if matches!(page, Page::Gallery(_)) {
            if take_swipe(LEFT) {
                view.step(true);
                return;
            }
            if take_swipe(RIGHT) {
                view.step(false);
                return;
            }
        }
        if let Some(target) = back_swipe_target(LEFT, view.origin.get(), view.face) {
            view.snapshot.take();
            view.go(Page::Closed);
            lv_display_trigger_activity(ptr::null_mut());
            lv_screen_load(target);
        }
    }
}

fn with_display<T>(callback: impl FnOnce() -> T) -> Option<T> {
    unsafe {
        if !bsp_display_lock(-1) {
            return None;
        }
        let out = callback();
        bsp_display_unlock();
        Some(out)
    }
}

extern "C" fn worker(arg: Widget) {
    let view = unsafe { &*arg.cast::<CameraScreen>() };
    let mut camera = Camera::new();
    let mut store = Store::default();
    let mut last = 0;
    loop {
        unsafe {
            ulTaskGenericNotifyTake(0, 1, u32::MAX);
        }
        let Some((ticket, page, release_camera)) = with_display(|| {
            (
                view.generation.load(Acquire),
                view.page.get(),
                view.release_camera.replace(false),
            )
        }) else {
            continue;
        };
        if last == ticket {
            continue;
        }
        last = ticket;
        if release_camera {
            let _ = camera.close(); // A failed release is retried before a fresh open.
        }
        match page {
            Page::Preview => {
                let result = store
                    .unmount()
                    .and_then(|()| view.stream(&mut camera, ticket))
                    .and_then(|()| camera.pause());
                if let Err(error) = result {
                    let error = camera.close().err().unwrap_or(error);
                    view.update(ticket, || {
                        view.take_frame();
                        view.controls([Some(c"Gallery"), Some(c"Retry"), None]);
                        view.status(error);
                    });
                }
            }
            Page::Saving => {
                let Some(frame) = with_display(|| view.snapshot.take()).flatten() else {
                    continue;
                };
                let result = store.save(&frame);
                let saved = result.is_ok();
                view.update(ticket, || match result {
                    Ok(id) => {
                        view.go(Page::Preview);
                        view.notice(&CString::new(format!("Saved photo {id}")).unwrap());
                    }
                    Err(Error::NeedsFormat) => {
                        view.snapshot.set(Some(frame));
                        view.go(Page::Setup);
                    }
                    Err(Error::Message(text)) => {
                        view.go(Page::Preview);
                        view.notice(text);
                    }
                });
                if saved {
                    store.reclaim();
                }
            }
            Page::Gallery(index) => view.browse(&mut store, index, ticket),
            Page::Formatting => {
                let result = store.format();
                view.update(ticket, || {
                    let frame = view.snapshot.take();
                    match result {
                        Ok(()) if frame.is_some() => {
                            view.snapshot.set(frame);
                            view.go(Page::Saving);
                        }
                        Ok(()) => view.go(Page::Gallery(None)),
                        Err(text) => {
                            view.go(Page::Preview);
                            view.notice(text);
                        }
                    }
                });
            }
            Page::Closed => {
                let _ = store.unmount();
            }
            Page::Setup | Page::ConfirmErase => {}
        }
    }
}
