#![cfg_attr(target_os = "none", no_std)]

extern crate alloc;
mod ai_button;
mod angle_game;
mod angle_screen;
mod audio;
mod breathing;
mod breathing_recording;
mod breathing_screen;
mod calendar;
mod camera;
mod camera_screen;
mod dashboard;
mod device;
mod face;
mod flights;
mod lvgl;
mod motion;
mod openai;
mod pairing;
mod photo_jpeg;
mod photo_store;
mod server_settings;
mod settings;
mod tls;
mod voice;
mod weather;
mod whisper;
mod wifi_picker;

use core::ffi::{c_int, c_void};

#[cfg(target_os = "none")]
mod runtime {
    use core::alloc::{GlobalAlloc, Layout};
    use core::ffi::c_void;

    unsafe extern "C" {
        fn memalign(alignment: usize, size: usize) -> *mut c_void;
        fn free(ptr: *mut c_void);
        fn abort() -> !;
    }

    struct Heap;
    unsafe impl GlobalAlloc for Heap {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            unsafe { memalign(layout.align().max(size_of::<usize>()), layout.size()).cast() }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
            unsafe { free(ptr.cast()) }
        }
    }
    #[global_allocator]
    static HEAP: Heap = Heap;
    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo) -> ! {
        unsafe { abort() }
    }
}

unsafe extern "C" {
    fn board_show() -> c_int;
    fn board_open_speaker(sample_rate: u32, volume: c_int) -> *mut c_void;
    fn board_write(speaker: *mut c_void, samples: *mut i16, bytes: usize) -> c_int;
    fn board_close_speaker(speaker: *mut c_void) -> c_int;
}

const SAMPLE_RATE: usize = 48_000;
const FADE_FRAMES: usize = SAMPLE_RATE / 100;

// One cycle of a 600 Hz triangle wave at 48 kHz. Fade both ends over 10 ms.
fn sample(frame: usize, tone_frames: usize) -> i16 {
    let phase = (frame % 80) as i32;
    let triangle = 20 - (phase - 40).abs();
    let fade = frame
        .min(tone_frames.saturating_sub(frame + 1))
        .min(FADE_FRAMES);
    (triangle * 350 * fade as i32 / FADE_FRAMES as i32) as i16
}

#[unsafe(no_mangle)]
pub extern "C" fn mosaic_demo() -> c_int {
    unsafe {
        let status = board_show();
        if status != 0 {
            return status;
        }
        let (status, _) = play_tone(250);
        audio::start_after_boot_tone();
        status
    }
}

// Keep the PCM buffer off the main task's stack until display setup returns.
// Report whether any samples were accepted, even if a later write or close failed.
#[inline(never)]
unsafe fn play_tone(duration_ms: usize) -> (c_int, bool) {
    unsafe {
        let speaker = board_open_speaker(SAMPLE_RATE as u32, 45);
        if speaker.is_null() {
            return (-1, false);
        }

        // The BSP uses stereo I²S slots for the mono speaker. Send the same
        // sample to both. The silent tail lets queued audio reach the DAC.
        let mut stereo = [0_i16; 480];
        let tone_frames = SAMPLE_RATE * duration_ms / 1000;
        let total_frames = tone_frames + SAMPLE_RATE / 5;
        let mut status = 0;
        let mut started = false;
        for start in (0..total_frames).step_by(stereo.len() / 2) {
            let frames = (total_frames - start).min(stereo.len() / 2);
            for (offset, pair) in stereo[..2 * frames].chunks_exact_mut(2).enumerate() {
                pair.fill(sample(start + offset, tone_frames));
            }
            status = board_write(speaker, stereo.as_mut_ptr(), frames * 4);
            if status != 0 {
                break;
            }
            started = true;
        }
        let close_status = board_close_speaker(speaker);
        (if status == 0 { close_status } else { status }, started)
    }
}
