use crate::{
    ai_button, audio,
    whisper::{self, Failure, SAMPLE_RATE},
};
use alloc::{boxed::Box, ffi::CString, sync::Arc};
use core::{
    ffi::{c_char, c_int, c_void},
    net::SocketAddrV4,
    ptr::{self, NonNull},
    slice,
    sync::atomic::{
        AtomicBool, AtomicPtr, AtomicU32,
        Ordering::{Acquire, Relaxed, Release},
    },
};

const MAX_SAMPLES: usize = 15 * SAMPLE_RATE;
const BLOCK: usize = SAMPLE_RATE / 50; // 20 ms of mono audio
static BUSY: AtomicBool = AtomicBool::new(false);

#[repr(C)]
struct SampleFormat {
    bits: u8,
    channels: u8,
    channel_mask: u16,
    rate: u32,
    mclk_multiple: c_int,
}

type Handle = *mut c_void;
unsafe extern "C" {
    fn bsp_audio_codec_microphone_init() -> Handle;
    fn esp_codec_dev_open(mic: Handle, format: *mut SampleFormat) -> c_int;
    fn esp_codec_dev_set_in_gain(mic: Handle, db: f32) -> c_int;
    fn esp_codec_dev_read(mic: Handle, data: *mut i16, bytes: c_int) -> c_int;
    fn esp_codec_dev_close(mic: Handle) -> c_int;
    fn heap_caps_malloc(size: usize, caps: u32) -> Handle;
    fn heap_caps_free(ptr: Handle);
    fn xTaskCreatePinnedToCore(
        task: extern "C" fn(Handle),
        name: *const c_char,
        stack_bytes: u32,
        arg: Handle,
        priority: u32,
        handle: *mut Handle,
        core: c_int,
    ) -> c_int;
    fn vTaskDelete(task: Handle);
    fn wifi_station_is_connected() -> bool;
}

struct Microphone(Handle);
impl Microphone {
    fn open() -> Result<Self, Failure> {
        let mic = unsafe { bsp_audio_codec_microphone_init() };
        let mut format = SampleFormat {
            bits: 16,
            channels: 1,
            channel_mask: 0,
            rate: SAMPLE_RATE as u32,
            mclk_multiple: 0,
        };
        if mic.is_null() || unsafe { esp_codec_dev_open(mic, &mut format) } != 0 {
            return Err("Microphone unavailable. Try again.");
        }
        let mic = Self(mic);
        if unsafe { esp_codec_dev_set_in_gain(mic.0, 30.0) } != 0 {
            return Err("Could not set microphone gain.");
        }
        Ok(mic)
    }
}
impl Drop for Microphone {
    fn drop(&mut self) {
        unsafe {
            esp_codec_dev_close(self.0);
        }
    }
}

struct Clip {
    data: NonNull<i16>,
    samples: usize,
}
impl Clip {
    fn new() -> Result<Self, Failure> {
        // ESP-IDF MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT. Keep internal RAM available for I2S and Wi-Fi.
        let data = unsafe { heap_caps_malloc(MAX_SAMPLES * 2, (1 << 10) | (1 << 2)) }.cast();
        Ok(Self {
            data: NonNull::new(data).ok_or("Not enough memory to record.")?,
            samples: 0,
        })
    }
    fn append(&mut self, samples: &[i16]) {
        assert!(self.samples + samples.len() <= MAX_SAMPLES);
        unsafe {
            self.data
                .as_ptr()
                .add(self.samples)
                .copy_from_nonoverlapping(samples.as_ptr(), samples.len());
        }
        self.samples += samples.len();
    }
    fn pcm(&self) -> &[u8] {
        // ESP32-S31 samples are signed little-endian PCM. Only the initialized prefix is sent.
        unsafe { slice::from_raw_parts(self.data.as_ptr().cast(), self.samples * 2) }
    }
}
impl Drop for Clip {
    fn drop(&mut self) {
        unsafe {
            heap_caps_free(self.data.as_ptr().cast());
        }
    }
}

pub(super) enum Outcome {
    ShortTap,
    Message(CString),
}

pub(super) struct Session {
    press: u32,
    server: SocketAddrV4,
    cancelled: AtomicBool,
    pub level: AtomicU32,
    pub transcribing: AtomicBool,
    // The worker publishes one boxed outcome. The UI or the last Arc takes ownership.
    result: AtomicPtr<Outcome>,
}

impl Session {
    pub fn start(press: u32, server: SocketAddrV4) -> Result<Arc<Self>, Failure> {
        if !audio::ready() {
            return Err("Starting audio. Press AI again in a moment.");
        }
        if !unsafe { wifi_station_is_connected() } {
            return Err("Connect to Wi-Fi in Settings, then hold AI.");
        }
        if BUSY.swap(true, Acquire) {
            return Err("Finishing the last recording. Try again in a moment.");
        }
        let session = Arc::new(Self {
            press,
            server,
            cancelled: AtomicBool::new(false),
            level: AtomicU32::new(0),
            transcribing: AtomicBool::new(false),
            result: AtomicPtr::new(ptr::null_mut()),
        });
        let arg = Arc::into_raw(session.clone());
        let status = unsafe {
            xTaskCreatePinnedToCore(
                worker,
                c"voice".as_ptr(),
                12_288,
                arg.cast_mut().cast(),
                4,
                ptr::null_mut(),
                i32::MAX,
            )
        };
        if status != 1 {
            unsafe {
                drop(Arc::from_raw(arg));
            }
            BUSY.store(false, Release);
            return Err("Could not start recording. Try again.");
        }
        Ok(session)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn take_result(&self) -> Option<Outcome> {
        let message = self.result.swap(ptr::null_mut(), Acquire);
        if message.is_null() {
            None
        } else {
            Some(*unsafe { Box::from_raw(message) })
        }
    }

    fn holding(&self) -> bool {
        !self.cancelled.load(Relaxed) && ai_button::still_held(self.press)
    }

    fn record(&self) -> Result<Option<Clip>, Failure> {
        if !self.holding() {
            return Ok(None);
        }
        let mut clip = Clip::new()?;
        let _codec = audio::lock_codec(1000).ok_or("Audio is busy. Hold AI and try again.")?;
        if !self.holding() {
            return Ok(None);
        }
        let mic = Microphone::open()?;
        let mut block = [0_i16; BLOCK];
        let mut peak = 0;
        while clip.samples < MAX_SAMPLES && self.holding() {
            if unsafe {
                esp_codec_dev_read(mic.0, block.as_mut_ptr(), size_of_val(&block) as c_int)
            } != 0
            {
                return Err("Microphone read failed. Try again.");
            }
            // Discard a block straddling release, including an immediate second press.
            if !self.holding() {
                break;
            }
            let amplitude = block
                .iter()
                .map(|s| u32::from(s.unsigned_abs()))
                .max()
                .unwrap_or(0);
            peak = peak.max(amplitude);
            self.level.store((amplitude / 160).min(32), Relaxed);
            clip.append(&block);
        }
        if clip.samples < SAMPLE_RATE / 8 {
            return Ok(None);
        }
        if peak < 16 {
            return Err("No speech detected. Hold AI and try again.");
        }
        Ok(Some(clip))
    }

    fn run(&self) -> Result<Outcome, Failure> {
        // The microphone is closed before any network I/O.
        let Some(clip) = self.record()? else {
            return Ok(Outcome::ShortTap);
        };
        if self.cancelled.load(Relaxed) {
            return Err("Cancelled");
        }
        self.transcribing.store(true, Release);
        whisper::transcribe(self.server, clip.pcm(), || self.cancelled.load(Relaxed))
            .map(Outcome::Message)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.take_result());
    }
}

extern "C" fn worker(arg: Handle) {
    {
        let session = unsafe { Arc::from_raw(arg.cast::<Session>()) };
        let result = session
            .run()
            .unwrap_or_else(|message| Outcome::Message(CString::new(message).unwrap()));
        BUSY.store(false, Release);
        session
            .result
            .store(Box::into_raw(Box::new(result)), Release);
    }
    unsafe {
        vTaskDelete(ptr::null_mut());
    }
}
