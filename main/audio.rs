use core::{
    ffi::{c_int, c_void},
    ptr,
    sync::atomic::{
        AtomicPtr,
        Ordering::{Acquire, Release},
    },
};

type Handle = *mut c_void;
static CODEC: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

unsafe extern "C" {
    fn esp_codec_dev_mutex_create() -> Handle;
    fn esp_codec_dev_mutex_lock(mutex: Handle, timeout_ms: c_int) -> c_int;
    fn esp_codec_dev_mutex_unlock(mutex: Handle) -> c_int;
}

pub(super) fn start_after_boot_tone() {
    let mutex = unsafe { esp_codec_dev_mutex_create() };
    if !mutex.is_null() {
        CODEC.store(mutex, Release);
    }
}

pub(super) fn ready() -> bool {
    !CODEC.load(Acquire).is_null()
}

// The ES8311 is shared. Release it only after the speaker or microphone has closed.
pub(super) struct CodecGuard(Handle);

pub(super) fn lock_codec(timeout_ms: c_int) -> Option<CodecGuard> {
    let mutex = CODEC.load(Acquire);
    (!mutex.is_null() && unsafe { esp_codec_dev_mutex_lock(mutex, timeout_ms) } == 0)
        .then(|| CodecGuard(mutex))
}

// Called on the flight worker. A voice recording can hold the codec for 15 seconds.
pub(super) fn play_flight_alert(still_nearby: impl Fn() -> bool) -> bool {
    if !still_nearby() {
        return false;
    }
    let Some(_codec) = lock_codec(16_000) else {
        return false;
    };
    still_nearby() && unsafe { crate::play_tone(120).1 }
}

impl Drop for CodecGuard {
    fn drop(&mut self) {
        unsafe {
            esp_codec_dev_mutex_unlock(self.0);
        }
    }
}
