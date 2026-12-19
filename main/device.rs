use alloc::{boxed::Box, vec::Vec};
use core::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};
unsafe extern "C" {
    fn nvs_open(ns: *const c_char, mode: c_int, out: *mut u32) -> c_int;
    fn nvs_close(handle: u32);
    fn nvs_commit(handle: u32) -> c_int;
    fn nvs_get_blob(handle: u32, key: *const c_char, buf: *mut c_void, len: *mut usize) -> c_int;
    fn nvs_set_blob(handle: u32, key: *const c_char, buf: *const c_void, len: usize) -> c_int;
    fn nvs_erase_key(handle: u32, key: *const c_char) -> c_int;
    fn xTaskCreatePinnedToCore(
        task: extern "C" fn(*mut c_void),
        name: *const c_char,
        stack_bytes: u32,
        arg: *mut c_void,
        priority: u32,
        handle: *mut *mut c_void,
        core: c_int,
    ) -> c_int;
    pub(crate) fn vTaskDelete(task: *mut c_void);
    fn bsp_display_lock(timeout_ms: i32) -> bool;
    fn bsp_display_unlock();
    fn esp_timer_get_time() -> i64;
}
pub(crate) fn seconds() -> i64 {
    (unsafe { esp_timer_get_time() }) / 1_000_000
}
pub(crate) fn spawn<T>(name: &CStr, task: T, entry: extern "C" fn(*mut c_void)) -> bool {
    spawn_with_stack(name, task, entry, 16384)
}
pub(crate) fn spawn_with_stack<T>(
    name: &CStr,
    task: T,
    entry: extern "C" fn(*mut c_void),
    stack_bytes: u32,
) -> bool {
    let arg = Box::into_raw(Box::new(task));
    if unsafe {
        xTaskCreatePinnedToCore(
            entry,
            name.as_ptr(),
            stack_bytes,
            arg.cast(),
            3,
            ptr::null_mut(),
            i32::MAX,
        )
    } != 1
    {
        unsafe { drop(Box::from_raw(arg)) };
        return false;
    }
    true
}

pub(crate) struct Nvs(u32);
impl Nvs {
    pub fn open(namespace: &CStr, write: bool) -> Option<Self> {
        let mut h = 0;
        (unsafe { nvs_open(namespace.as_ptr(), i32::from(write), &mut h) } == 0).then(|| Self(h))
    }
    pub fn read(&self, key: &CStr) -> Option<Vec<u8>> {
        self.read_bounded(key, 1024)
    }
    pub fn read_bounded(&self, key: &CStr, limit: usize) -> Option<Vec<u8>> {
        self.read_checked(key, limit).ok().flatten()
    }
    // Read-modify-write callers must distinguish a new key from a failed read.
    pub fn read_checked(&self, key: &CStr, limit: usize) -> Result<Option<Vec<u8>>, ()> {
        const ESP_ERR_NVS_NOT_FOUND: i32 = 0x1102;
        // Configuration is read during display startup on the main task.
        let mut len = limit;
        let mut buf = Vec::<u8>::new();
        buf.try_reserve_exact(len).map_err(|_| ())?;
        buf.resize(len, 0);
        let status =
            unsafe { nvs_get_blob(self.0, key.as_ptr(), buf.as_mut_ptr().cast(), &mut len) };
        if status == ESP_ERR_NVS_NOT_FOUND {
            return Ok(None);
        }
        if status != 0 || len > buf.len() {
            return Err(());
        }
        buf.truncate(len);
        Ok(Some(buf))
    }
    pub fn store<T: serde::Serialize>(&self, key: &CStr, value: Option<&T>) -> bool {
        let result = if let Some(v) = value {
            let Ok(data) = serde_json::to_vec(v) else {
                return false;
            };
            unsafe { nvs_set_blob(self.0, key.as_ptr(), data.as_ptr().cast(), data.len()) }
        } else {
            unsafe { nvs_erase_key(self.0, key.as_ptr()) }
        };
        result == 0 && unsafe { nvs_commit(self.0) } == 0
    }
}
impl Drop for Nvs {
    fn drop(&mut self) {
        unsafe { nvs_close(self.0) }
    }
}

// Mutations, whether from LVGL callbacks or task completions, are serialized by
// the display lock. Workers hold only a raw pointer to this lifetime-long model.
pub(crate) unsafe fn with_display<M, T>(ui: *mut M, f: impl FnOnce(&mut M) -> T) -> Option<T> {
    with_display_lock(|| f(unsafe { &mut *ui }))
}

pub(crate) fn with_display_lock<T>(f: impl FnOnce() -> T) -> Option<T> {
    if !unsafe { bsp_display_lock(-1) } {
        return None;
    }
    let out = f();
    unsafe { bsp_display_unlock() };
    Some(out)
}
