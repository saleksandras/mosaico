use crate::{
    board_close_speaker, board_open_speaker, board_write,
    breathing::{BREATHS, Phase},
};
use core::{
    ffi::{c_char, c_int, c_void},
    ptr,
    sync::atomic::{
        AtomicPtr,
        Ordering::{Acquire, Release},
    },
};

type Handle = *mut c_void;
static CODEC: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static PLAYER: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

unsafe extern "C" {
    fn esp_codec_dev_mutex_create() -> Handle;
    fn esp_codec_dev_mutex_lock(mutex: Handle, timeout_ms: c_int) -> c_int;
    fn esp_codec_dev_mutex_unlock(mutex: Handle) -> c_int;
    fn xTaskCreatePinnedToCore(
        task: extern "C" fn(Handle),
        name: *const c_char,
        stack: u32,
        arg: Handle,
        priority: u32,
        out: *mut Handle,
        core: c_int,
    ) -> c_int;
    fn xTaskGenericNotify(
        task: Handle,
        index: u32,
        value: u32,
        action: u32,
        old: *mut u32,
    ) -> c_int;
    fn xTaskGenericNotifyWait(
        index: u32,
        clear_entry: u32,
        clear_exit: u32,
        value: *mut u32,
        ticks: u32,
    ) -> c_int;
}

pub(super) fn start_after_boot_tone() {
    let mutex = unsafe { esp_codec_dev_mutex_create() };
    if !mutex.is_null() {
        CODEC.store(mutex, Release);
        let mut task = ptr::null_mut();
        if unsafe {
            xTaskCreatePinnedToCore(
                player,
                c"breath_audio".as_ptr(),
                4096,
                ptr::null_mut(),
                3,
                &mut task,
                i32::MAX,
            )
        } == 1
        {
            PLAYER.store(task, Release);
        }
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

const SILENT: u32 = 0;
const INHALING: u32 = 1;
const EXHALING: u32 = 2;

const CALIBRATED: u32 = 3;

pub(super) fn announce(previous: Option<Phase>, phase: Option<Phase>) {
    let cue = match phase {
        Some(Phase::LearnIn(_) | Phase::Inhaling) => INHALING,
        Some(Phase::LearnOut(_) | Phase::Exhaling) => EXHALING,
        Some(Phase::Still) if previous == Some(Phase::LearnOut(BREATHS)) => CALIBRATED,
        _ => SILENT,
    };
    let task = PLAYER.load(Acquire);
    if !task.is_null() {
        // eSetValueWithOverwrite: only the newest phase is relevant.
        unsafe {
            xTaskGenericNotify(task, 0, cue, 3, ptr::null_mut());
        }
    }
}

fn receive(ticks: u32) -> Option<u32> {
    let mut cue = SILENT;
    (unsafe { xTaskGenericNotifyWait(0, 0, u32::MAX, &mut cue, ticks) } == 1).then_some(cue)
}

extern "C" fn player(_: Handle) {
    let mut next = None;
    loop {
        let clip: &[u8] = match next.take().or_else(|| receive(u32::MAX)) {
            Some(CALIBRATED) => {
                if let Some(_codec) = lock_codec(400) {
                    next = receive(0);
                    if next.is_none() {
                        unsafe {
                            crate::play_tone(90);
                        }
                    }
                }
                continue;
            }
            Some(INHALING) => include_bytes!("audio/inhaling.pcm"),
            Some(EXHALING) => include_bytes!("audio/exhaling.pcm"),
            _ => continue,
        };
        next = play(clip);
    }
}

fn play(clip: &[u8]) -> Option<u32> {
    // A flight tone and its DMA tail take about 320 ms.
    let _codec = lock_codec(400)?;
    let speaker = unsafe { board_open_speaker(16_000, 45) };
    if speaker.is_null() {
        return None;
    }
    // The clips include a silent tail to flush DMA. Poll for cancellation between
    // 15 ms blocks, including when navigation or a new phase interrupts a word.
    let mut stereo = [0_i16; 480];
    let mut next = None;
    for block in clip.chunks(480) {
        next = receive(0);
        if next.is_some() {
            break;
        }
        for (sample, pair) in block.chunks_exact(2).zip(stereo.chunks_exact_mut(2)) {
            pair.fill(i16::from_le_bytes([sample[0], sample[1]]));
        }
        if unsafe { board_write(speaker, stereo.as_mut_ptr(), block.len() * 2) } != 0 {
            break;
        }
    }
    unsafe {
        board_close_speaker(speaker);
    }
    next
}
