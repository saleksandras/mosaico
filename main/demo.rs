#![no_std]

use core::ffi::{c_char, c_int, c_void};

unsafe extern "C" {
    fn board_show(text: *const c_char) -> c_int;
    fn board_open_speaker(sample_rate: u32, volume: c_int) -> *mut c_void;
    fn board_write(speaker: *mut c_void, samples: *mut i16, bytes: usize) -> c_int;
    fn board_close_speaker(speaker: *mut c_void) -> c_int;
}

const SAMPLE_RATE: usize = 48_000;
const TONE_FRAMES: usize = SAMPLE_RATE / 4;
const FADE_FRAMES: usize = SAMPLE_RATE / 100;

// One cycle of a 600 Hz triangle wave at 48 kHz. Fade both ends over 10 ms.
fn sample(frame: usize) -> i16 {
    let phase = (frame % 80) as i32;
    let triangle = 20 - (phase - 40).abs();
    let fade = frame
        .min(TONE_FRAMES.saturating_sub(frame + 1))
        .min(FADE_FRAMES);
    (triangle * 350 * fade as i32 / FADE_FRAMES as i32) as i16
}

#[unsafe(no_mangle)]
pub extern "C" fn mosaic_demo() -> c_int {
    // The BSP copies the label. The speaker handle stays valid until close.
    unsafe {
        let status = board_show(c"Hello, Mosaic!".as_ptr());
        if status != 0 {
            return status;
        }
        let speaker = board_open_speaker(SAMPLE_RATE as u32, 45);
        if speaker.is_null() {
            return -1;
        }

        // The BSP uses stereo I²S slots for the mono speaker. Send the same
        // sample to both. The silent tail lets queued audio reach the DAC.
        let mut stereo = [0_i16; 480];
        let total_frames = TONE_FRAMES + SAMPLE_RATE / 5;
        let mut status = 0;
        for start in (0..total_frames).step_by(stereo.len() / 2) {
            let frames = (total_frames - start).min(stereo.len() / 2);
            for (offset, pair) in stereo[..2 * frames].chunks_exact_mut(2).enumerate() {
                pair.fill(sample(start + offset));
            }
            status = board_write(speaker, stereo.as_mut_ptr(), frames * 4);
            if status != 0 {
                break;
            }
        }
        let close_status = board_close_speaker(speaker);
        if status == 0 { close_status } else { status }
    }
}
