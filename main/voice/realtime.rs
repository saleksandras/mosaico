use super::{BLOCKS, Failure, Handle, Outcome, Session, audio, server_settings, websocket};
use crate::device;
use alloc::{boxed::Box, ffi::CString, string::String, sync::Arc, vec::Vec};
use base64ct::{Base64, Encoding};
use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use serde::Deserialize;

pub(super) const RATE: usize = 24_000;
const INVALID: Failure = "Unexpected Realtime reply.";
const INCOMPLETE: Failure = "Voice reply interrupted. Hold AI to try again.";
const CONFIG: &[u8] = br#"{
    "type": "session.update",
    "session": {
        "type": "realtime",
        "output_modalities": ["audio"],
        "instructions": "Answer in English. Prefer a single sentence under 15 words. Skip greetings, introductions and repetition. Give longer explanations only when explicitly requested.",
        "audio": {
            "input": {"format": {"type": "audio/pcm", "rate": 24000}, "turn_detection": null},
            "output": {"format": {"type": "audio/pcm", "rate": 24000}, "voice": "marin"}
        }
    }
}"#;
const COMMIT: &[u8] = br#"{"type":"input_audio_buffer.commit"}"#;
const RESPOND: &[u8] = br#"{"type":"response.create"}"#;

unsafe extern "C" {
    fn vTaskDelay(ticks: u32);
}

// The recorder runs independently of DNS, TLS and slow uploads. Reserve one
// large buffer (PSRAM on Mosaic) so the microphone never allocates per sample.
// Only the final slot holds End. Boxing Samples would allocate 50 times a second.
#[allow(clippy::large_enum_variant)]
enum Packet {
    Samples([i16; RATE / 50]),
    End(Result<bool, Failure>),
}

struct Recording {
    slots: Vec<UnsafeCell<MaybeUninit<Packet>>>,
    published: AtomicUsize,
}

// Only the non-cloneable Writer initializes slots, in order, exactly once.
// A reader may borrow only immutable slots below the acquired watermark.
unsafe impl Sync for Recording {}
struct Writer(Arc<Recording>);

impl Recording {
    fn channel() -> Result<(Writer, Arc<Self>), Failure> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(BLOCKS + 1)
            .map_err(|_| "Not enough memory to record.")?;
        slots.resize_with(BLOCKS + 1, || UnsafeCell::new(MaybeUninit::uninit()));
        let recording = Arc::new(Self {
            slots,
            published: AtomicUsize::new(0),
        });
        Ok((Writer(recording.clone()), recording))
    }

    fn get(&self, index: usize) -> Option<&Packet> {
        if index >= self.published.load(Acquire) {
            return None;
        }
        Some(unsafe { (&*self.slots[index].get()).assume_init_ref() })
    }
}

impl Writer {
    fn push(&mut self, packet: Packet) {
        let index = self.0.published.load(Relaxed);
        unsafe { (*self.0.slots[index].get()).write(packet) };
        self.0.published.store(index + 1, Release);
    }
}

type Capture = (Arc<Session>, u32, Writer);
extern "C" fn capture(arg: Handle) {
    {
        let (session, press, mut writer) = *unsafe { Box::from_raw(arg.cast::<Capture>()) };
        let result = session.capture(press, RATE, |block| {
            writer.push(Packet::Samples(block.try_into().unwrap()));
        });
        if matches!(result, Ok(true)) {
            session.publish(Outcome::Progress(c"Thinking...".into()));
        }
        writer.push(Packet::End(result));
    }
    unsafe { device::vTaskDelete(core::ptr::null_mut()) };
}

pub(super) fn run(session: &Arc<Session>, press: u32) -> Result<Outcome, Failure> {
    let key =
        server_settings::api_key().ok_or("Add a key in Settings > OpenAI API key to use voice.")?;
    let (writer, recording) = Recording::channel()?;
    if !device::spawn_with_stack(
        c"voice_mic",
        (session.clone(), press, writer),
        capture,
        8192,
    ) {
        return Err("Could not start the microphone.");
    }
    let result = upload(session, &recording, &key);
    // Stop capture on an early handshake or upload failure. Wait for the
    // producer to release the microphone before accepting another turn.
    if result.is_err() {
        session.cancel();
    }
    while Arc::strong_count(&recording) > 1 {
        unsafe { vTaskDelay(1) };
    }
    // Release the full 15-second recording before buffering incoming speech.
    drop(recording);
    drop(key);
    let Some(mut ws) = result? else {
        return Ok(Outcome::ShortTap);
    };
    let reply = receive(&mut ws, &mut Vec::new(), session);
    ws.close();
    reply
}

fn upload<'a>(
    session: &'a Session,
    recording: &Recording,
    key: &core::ffi::CStr,
) -> Result<Option<websocket::Socket<websocket::Connection<'a>>>, Failure> {
    let mut detector = super::vad::Detector::default();
    let mut socket = None;
    let mut pcm = Vec::with_capacity(8 * RATE / 50 * 2);
    let mut buf = Vec::new();
    for index in 0..=BLOCKS {
        let packet = loop {
            if session.cancelled.load(Relaxed) {
                return Err("Cancelled");
            }
            if let Some(packet) = recording.get(index) {
                break packet;
            }
            unsafe { vTaskDelay(1) };
        };
        match packet {
            Packet::Samples(block) => {
                let ready = detector.push(block);
                if ready.is_empty() {
                    continue;
                }
                // Open a paid session only after sustained speech is detected.
                if socket.is_none() {
                    let mut ws = websocket::connect(key, &session.cancelled)?;
                    ws.send(CONFIG)?;
                    loop {
                        ws.next(&mut buf)?;
                        let event = parse(&buf)?;
                        if event.kind == "session.updated" {
                            break;
                        }
                    }
                    socket = Some(ws);
                }
                let ws = socket.as_mut().ok_or(INVALID)?;
                for i in ready {
                    let Some(Packet::Samples(samples)) = recording.get(i) else {
                        return Err(INVALID);
                    };
                    for sample in samples {
                        pcm.extend_from_slice(&sample.to_le_bytes());
                    }
                    if pcm.len() >= 4 * RATE / 50 * 2 {
                        append(ws, &pcm)?;
                        pcm.clear();
                    }
                }
            }
            Packet::End(result) => {
                if !(*result)? {
                    return Ok(None);
                }
                break;
            }
        }
    }
    let mut ws = socket.ok_or("No speech detected. Hold AI and try again.")?;
    if !pcm.is_empty() {
        append(&mut ws, &pcm)?;
    }
    ws.send(COMMIT)?;
    ws.send(RESPOND)?;
    Ok(Some(ws))
}

fn append(ws: &mut websocket::Socket<impl websocket::Wire>, pcm: &[u8]) -> Result<(), Failure> {
    let mut msg = String::from(r#"{"type":"input_audio_buffer.append","audio":""#);
    msg.push_str(&Base64::encode_string(pcm));
    msg.push_str(r#""}"#);
    ws.send(msg.as_bytes())
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    delta: Option<String>,
    transcript: Option<String>,
    response: Option<Status<'a>>,
    error: Option<ApiError<'a>>,
}
#[derive(Deserialize)]
struct Status<'a> {
    status: &'a str,
}
#[derive(Deserialize)]
struct ApiError<'a> {
    code: Option<&'a str>,
}

fn parse(buf: &[u8]) -> Result<Event<'_>, Failure> {
    let event: Event = serde_json::from_slice(buf).map_err(|_| INVALID)?;
    if event.kind == "error" {
        return Err(match event.error.and_then(|e| e.code) {
            Some("invalid_api_key" | "model_not_found" | "permission_denied") => {
                "Check your OpenAI key and Realtime access."
            }
            Some("insufficient_quota" | "rate_limit_exceeded") => {
                "OpenAI limit reached. Check API credits."
            }
            Some("input_audio_buffer_commit_empty") => "Hold AI longer while speaking.",
            _ => "OpenAI could not start a voice reply. Try again.",
        });
    }
    Ok(event)
}

fn receive(
    ws: &mut websocket::Socket<impl websocket::Wire>,
    buf: &mut Vec<u8>,
    session: &Session,
) -> Result<Outcome, Failure> {
    let mut caption = String::new();
    let mut speaker = None;
    loop {
        ws.next(buf)?;
        let event = parse(buf)?;
        match event.kind {
            "response.output_audio.delta" => {
                let mut encoded = event.delta.ok_or(INVALID)?.into_bytes();
                let pcm = Base64::decode_in_place(&mut encoded).map_err(|_| INVALID)?;
                if pcm.is_empty() {
                    continue;
                }
                if speaker.is_none() {
                    speaker = Some(Speaker::open()?);
                    session.speaking.store(true, Release);
                    if caption.is_empty() {
                        session.publish(Outcome::Progress(c"Speaking...".into()));
                    }
                }
                speaker.as_mut().ok_or(INVALID)?.play(pcm, session)?;
            }
            "response.output_audio_transcript.delta" | "response.output_audio_transcript.done" => {
                if let Some(full) = event.transcript {
                    caption = full;
                } else if let Some(part) = event.delta {
                    caption.push_str(&part);
                }
                if caption.len() > 8192 {
                    return Err("Voice reply too long.");
                }
                session.publish(Outcome::Progress(
                    CString::new(caption.as_str()).map_err(|_| INVALID)?,
                ));
            }
            "response.done" => {
                crate::usage::record(crate::usage::Model::RealtimeMini, buf);
                if event.response.map(|r| r.status) != Some("completed") {
                    return Err(INCOMPLETE);
                }
                let mut speaker = speaker.ok_or("OpenAI returned no speech. Try again.")?;
                speaker.finish(session)?;
                if caption.is_empty() {
                    caption.push_str("Tap to dismiss.");
                }
                return Ok(Outcome::Message(
                    CString::new(caption).map_err(|_| INVALID)?,
                ));
            }
            _ => (),
        }
    }
}

// The ES8311 speaker consumes two I2S slots even on the mono board.
struct Speaker {
    handle: Handle,
    _codec: audio::CodecGuard,
    low: Option<u8>,
}
impl Speaker {
    fn open() -> Result<Self, Failure> {
        let guard = audio::lock_codec(1000).ok_or("Audio is busy. Try again.")?;
        let handle = unsafe { crate::board_open_speaker(RATE as u32, 45) };
        if handle.is_null() {
            return Err("Speaker unavailable. Try again.");
        }
        Ok(Self {
            handle,
            _codec: guard,
            low: None,
        })
    }
    fn play(&mut self, pcm: &[u8], session: &Session) -> Result<(), Failure> {
        let mut stereo = [0i16; 480];
        for chunk in pcm.chunks(480) {
            if session.cancelled.load(Relaxed) {
                return Err("Cancelled");
            }
            let (n, peak) = expand(chunk, &mut self.low, &mut stereo);
            session.level.store((peak / 160).min(32), Relaxed);
            if n > 0 && unsafe { crate::board_write(self.handle, stereo.as_mut_ptr(), n * 2) } != 0
            {
                return Err("Speaker playback failed.");
            }
        }
        Ok(())
    }
    fn finish(&mut self, session: &Session) -> Result<(), Failure> {
        if self.low.is_some() {
            return Err(INCOMPLETE);
        }
        // Let queued samples reach the DAC before closing, as for the boot tone.
        for _ in 0..20 {
            self.play(&[0; 480], session)?;
        }
        Ok(())
    }
}
impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe {
            crate::board_close_speaker(self.handle);
        }
    }
}

fn expand(chunk: &[u8], low: &mut Option<u8>, stereo: &mut [i16]) -> (usize, u32) {
    let mut n = 0;
    let mut peak = 0;
    for &byte in chunk {
        if let Some(lo) = low.take() {
            let sample = i16::from_le_bytes([lo, byte]);
            stereo[n..n + 2].fill(sample);
            peak = peak.max(u32::from(sample.unsigned_abs()));
            n += 2;
        } else {
            *low = Some(byte);
        }
    }
    (n, peak)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn push_to_talk_uses_matching_pcm_rates_and_manual_commit() {
        let json: serde_json::Value = serde_json::from_slice(CONFIG).unwrap();
        let audio = &json["session"]["audio"];
        assert_eq!(json["type"], "session.update");
        assert_eq!(
            audio["input"].get("turn_detection"),
            Some(&serde_json::Value::Null)
        );
        for direction in ["input", "output"] {
            assert_eq!(audio[direction]["format"]["type"], "audio/pcm");
            assert_eq!(audio[direction]["format"]["rate"], RATE);
        }
        assert_eq!(parse(COMMIT).unwrap().kind, "input_audio_buffer.commit");
        assert_eq!(parse(RESPOND).unwrap().kind, "response.create");
    }

    #[test]
    fn slow_connection_can_drain_the_whole_recording_in_order() {
        let (mut writer, reader) = Recording::channel().unwrap();
        assert!(reader.get(0).is_none());
        let task = std::thread::spawn(move || {
            for i in 0..BLOCKS {
                writer.push(Packet::Samples([i as i16; RATE / 50]));
            }
            writer.push(Packet::End(Ok(true)));
        });
        task.join().unwrap();
        for i in 0..BLOCKS {
            let Some(Packet::Samples(block)) = reader.get(i) else {
                panic!()
            };
            assert_eq!(*block, [i as i16; RATE / 50]);
        }
        assert!(matches!(reader.get(BLOCKS), Some(Packet::End(Ok(true)))));
    }

    #[test]
    fn signed_mono_survives_odd_audio_boundaries_in_both_channels() {
        let mut low = None;
        let mut stereo = [0; 8];
        assert_eq!(expand(&[0x34], &mut low, &mut stereo), (0, 0));
        assert_eq!(
            expand(&[0x12, 0, 128, 255, 255], &mut low, &mut stereo),
            (6, 32768)
        );
        assert_eq!(&stereo[..6], &[0x1234, 0x1234, i16::MIN, i16::MIN, -1, -1]);
        assert_eq!(low, None);
    }

    #[test]
    fn events_handle_escaped_captions_and_do_not_echo_sensitive_errors() {
        let event =
            parse(br#"{"type":"response.output_audio_transcript.delta","delta":"Hi\n\u010d"}"#)
                .unwrap();
        assert_eq!(event.delta.as_deref(), Some("Hi\nč"));
        let err =
            parse(br#"{"type":"error","error":{"code":"invalid_api_key","message":"secret"}}"#)
                .err()
                .unwrap();
        assert!(!err.contains("secret"));
        assert!(err.contains("key"));
        let done = parse(br#"{"type":"response.done","response":{"status":"cancelled"}}"#).unwrap();
        assert_ne!(done.response.unwrap().status, "completed");
    }
}
