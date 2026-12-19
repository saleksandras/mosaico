use crate::{
    ai_button, audio, openai, server_settings,
    whisper::{self, Failure, SAMPLE_RATE},
};
use alloc::{boxed::Box, ffi::CString, format, string::String, sync::Arc};
use core::{
    ffi::{c_char, c_int, c_void},
    net::SocketAddrV4,
    ptr::{self, NonNull},
    slice,
    sync::atomic::{
        AtomicBool, AtomicPtr, AtomicU32,
        Ordering::{AcqRel, Acquire, Relaxed, Release},
    },
};

mod realtime;
mod vad;
mod websocket;

const BLOCKS: usize = 15 * 50; // 15 seconds of 20 ms blocks
const MAX_SAMPLES: usize = BLOCKS * (SAMPLE_RATE / 50);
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
    fn open(rate: usize) -> Result<Self, Failure> {
        let mic = unsafe { bsp_audio_codec_microphone_init() };
        let mut format = SampleFormat {
            bits: 16,
            channels: 1,
            channel_mask: 0,
            rate: rate as u32,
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

pub(super) enum Request {
    Record { press: u32, server: SocketAddrV4 },
    Realtime { press: u32 },
    Retry(CString),
}

pub(super) enum Outcome {
    Progress(CString),
    AnswerFailed {
        question: CString,
        reason: Failure,
        partial: String,
    },
    ShortTap,
    Message(CString),
}

pub(super) struct Session {
    cancelled: AtomicBool,
    pub realtime: bool,
    pub speaking: AtomicBool,
    pub level: AtomicU32,
    pub transcribing: AtomicBool,
    // A single-slot mailbox coalesces fast answer updates between LVGL ticks.
    result: AtomicPtr<Outcome>,
}

impl Session {
    pub fn start(request: Request) -> Result<Arc<Self>, Failure> {
        if !matches!(request, Request::Retry(_)) && !audio::ready() {
            return Err("Starting audio. Press AI again in a moment.");
        }
        if !unsafe { wifi_station_is_connected() } {
            return Err("Connect to Wi-Fi in Settings.");
        }
        if BUSY.swap(true, Acquire) {
            return Err("Voice request still closing. Try again in a moment.");
        }
        let session = Arc::new(Self {
            cancelled: AtomicBool::new(false),
            realtime: matches!(request, Request::Realtime { .. }),
            speaking: AtomicBool::new(false),
            level: AtomicU32::new(0),
            transcribing: AtomicBool::new(false),
            result: AtomicPtr::new(ptr::null_mut()),
        });
        let arg = Box::into_raw(Box::new((session.clone(), request)));
        let status = unsafe {
            xTaskCreatePinnedToCore(
                worker,
                c"voice".as_ptr(),
                if session.realtime { 24_576 } else { 16_384 },
                arg.cast(),
                4,
                ptr::null_mut(),
                i32::MAX,
            )
        };
        if status != 1 {
            unsafe {
                drop(Box::from_raw(arg));
            }
            BUSY.store(false, Release);
            return Err("Could not start the voice request.");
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

    fn publish(&self, outcome: Outcome) {
        let old = self.result.swap(Box::into_raw(Box::new(outcome)), AcqRel);
        if !old.is_null() {
            unsafe { drop(Box::from_raw(old)) };
        }
    }

    fn holding(&self, press: u32) -> bool {
        !self.cancelled.load(Relaxed) && ai_button::still_held(press)
    }

    fn capture(
        &self,
        press: u32,
        rate: usize,
        mut append: impl FnMut(&[i16]),
    ) -> Result<bool, Failure> {
        if !self.holding(press) {
            return Ok(false);
        }
        let _codec = audio::lock_codec(1000).ok_or("Audio is busy. Hold AI and try again.")?;
        if !self.holding(press) {
            return Ok(false);
        }
        let mic = Microphone::open(rate)?;
        let mut buf = [0_i16; realtime::RATE / 50];
        let block = &mut buf[..rate / 50];
        let mut peak = 0;
        let mut samples = 0;
        while samples < BLOCKS * block.len() && self.holding(press) {
            if unsafe { esp_codec_dev_read(mic.0, block.as_mut_ptr(), size_of_val(block) as c_int) }
                != 0
            {
                return Err("Microphone read failed. Try again.");
            }
            // Discard a block straddling release, including an immediate second press.
            if !self.holding(press) {
                break;
            }
            let amplitude = block
                .iter()
                .map(|s| u32::from(s.unsigned_abs()))
                .max()
                .unwrap_or(0);
            peak = peak.max(amplitude);
            self.level.store((amplitude / 160).min(32), Relaxed);
            append(block);
            samples += block.len();
        }
        if samples < rate / 8 {
            return Ok(false);
        }
        if peak < 16 {
            return Err("No speech detected. Hold AI and try again.");
        }
        Ok(true)
    }

    fn run(self: &Arc<Self>, request: Request) -> Result<Outcome, Failure> {
        let cancelled = || self.cancelled.load(Relaxed);
        let question = match request {
            Request::Realtime { press } => return realtime::run(self, press),
            Request::Record { press, server } => {
                let mut clip = Clip::new()?;
                if !self.capture(press, SAMPLE_RATE, |b| clip.append(b))? {
                    return Ok(Outcome::ShortTap);
                };
                if cancelled() {
                    return Err("Cancelled");
                }
                self.transcribing.store(true, Release);
                whisper::transcribe(server, clip.pcm(), cancelled)?
            } // Release the recording buffer before opening a TLS connection.
            Request::Retry(question) => question,
        };
        if cancelled() {
            return Err("Cancelled");
        }
        let Some(key) = server_settings::api_key() else {
            return Ok(Outcome::Message(question));
        };
        let text = question.to_str().map_err(|_| "Invalid transcript.")?;
        self.publish(Outcome::Progress(
            CString::new(format!("{text}\n\nThinking...")).unwrap(),
        ));
        let mut answer = String::new();
        match openai::answer(text, &key, cancelled, &mut answer, |answer| {
            self.publish(Outcome::Progress(CString::new(answer).unwrap()));
        }) {
            Ok(()) => Ok(Outcome::Message(CString::new(answer).unwrap())),
            Err(reason) => Ok(Outcome::AnswerFailed {
                question,
                reason,
                partial: answer,
            }),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.take_result());
    }
}

extern "C" fn worker(arg: Handle) {
    {
        let (session, request) = *unsafe { Box::from_raw(arg.cast::<(Arc<Session>, Request)>()) };
        let result = session
            .run(request)
            .unwrap_or_else(|message| Outcome::Message(CString::new(message).unwrap()));
        BUSY.store(false, Release);
        session.publish(result);
    }
    unsafe {
        vTaskDelete(ptr::null_mut());
    }
}
