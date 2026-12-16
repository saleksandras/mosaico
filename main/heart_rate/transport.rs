//! Shared, nonblocking handoff from the ESP-IDF host task to LVGL.
use super::{Event, nimble};
use crate::device;
use core::{
    ffi::{c_int, c_void},
    mem::MaybeUninit,
    ptr,
    sync::atomic::{
        AtomicPtr, AtomicU8,
        Ordering::{Acquire, Release},
    },
};

pub(super) type Arg = *mut c_void;
unsafe extern "C" {
    fn esp_timer_get_time() -> i64;
    fn btdm_lp_get_lpclk_src() -> c_int;
    fn xQueueGenericCreate(count: u32, size: u32, kind: u8) -> Arg;
    fn xQueueGenericSend(queue: Arg, data: *const c_void, wait: u32, position: c_int) -> c_int;
    fn xQueueReceive(queue: Arg, data: Arg, wait: u32) -> c_int;
    fn uxQueueSpacesAvailable(queue: Arg) -> u32;
}

// The host never waits for LVGL. Tag each operation so callbacks already in
// flight when a screen closes cannot update a later connection.
type Message = (usize, Event);
static QUEUE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
pub(super) static HOST: AtomicU8 = AtomicU8::new(OFF);
const OFF: u8 = 0;
const STARTING: u8 = 1;
pub(super) const RUNNING: u8 = 2;
pub(super) const FAILED: u8 = 3;

pub(super) fn start() {
    if matches!(HOST.load(Acquire), STARTING | RUNNING) {
        return;
    }
    if QUEUE.load(Acquire).is_null() {
        let q = unsafe { xQueueGenericCreate(32, size_of::<Message>() as u32, 0) };
        if q.is_null() {
            HOST.store(FAILED, Release);
            return;
        }
        QUEUE.store(q, Release);
    }
    HOST.store(STARTING, Release);
    if !device::spawn_with_stack(c"hr_init", (), nimble::initialize, 8192) {
        HOST.store(FAILED, Release);
    }
}

pub(super) fn unavailable() -> bool {
    HOST.load(Acquire) == FAILED
}

pub(super) fn millis() -> i64 {
    unsafe { esp_timer_get_time() / 1_000 }
}

// Read the S31 controller's selected source after initialization. The system
// RTC can use a different clock. Values are from hal/modem_clock_types.h.
pub(super) fn clock() -> &'static str {
    match unsafe { btdm_lp_get_lpclk_src() } {
        0 => "RC slow",
        1 => "RC fast",
        2 => "Main XTAL",
        3 => "32 kHz RC",
        4 => "32 kHz XTAL",
        5 => "32 kHz ext.",
        _ => "Clock unknown",
    }
}

pub(super) fn post(arg: Arg, event: Event) {
    let q = QUEUE.load(Acquire);
    // Reserve control-event capacity in a busy RF environment.
    if matches!(event, Event::Found(..) | Event::Sample(..))
        && unsafe { uxQueueSpacesAvailable(q) < 6 }
    {
        return;
    }
    let msg: Message = (arg as usize, event);
    unsafe { xQueueGenericSend(q, ptr::from_ref(&msg).cast(), 0, 0) };
}

pub(super) fn poll() -> Option<Message> {
    let q = QUEUE.load(Acquire);
    let mut msg = MaybeUninit::<Message>::uninit();
    if q.is_null() || unsafe { xQueueReceive(q, msg.as_mut_ptr().cast(), 0) } == 0 {
        return None;
    }
    Some(unsafe { msg.assume_init() })
}
