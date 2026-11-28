use alloc::{ffi::CString, format, string::String, vec::Vec};
use core::{
    ffi::{c_char, c_int, c_void},
    net::SocketAddrV4,
};
use serde::Deserialize;

pub(super) const SAMPLE_RATE: usize = 16_000;
pub(super) type Failure = &'static str;
const UNAVAILABLE: Failure = "Can't reach Whisper. Check your Mac and server address.";
const INVALID: Failure = "Unexpected response from Whisper.";
const MAX_RESPONSE: usize = 16 * 1024;
const BOUNDARY: &str = "----MosaicVoiceForm3e9f84bc";
fn wav_header(bytes: usize) -> [u8; 44] {
    let mut wav = [0u8; 44];
    wav[..4].copy_from_slice(b"RIFF");
    wav[8..16].copy_from_slice(b"WAVEfmt ");
    wav[16..20].copy_from_slice(&16_u32.to_le_bytes()); // PCM format block size
    wav[20..22].copy_from_slice(&1_u16.to_le_bytes()); // linear PCM
    wav[22..24].copy_from_slice(&1_u16.to_le_bytes()); // mono
    wav[32..34].copy_from_slice(&2_u16.to_le_bytes()); // block alignment
    wav[34..36].copy_from_slice(&16_u16.to_le_bytes());
    wav[36..40].copy_from_slice(b"data");
    wav[4..8].copy_from_slice(&(36 + bytes as u32).to_le_bytes());
    wav[24..28].copy_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    wav[28..32].copy_from_slice(&(SAMPLE_RATE as u32 * 2).to_le_bytes());
    wav[40..44].copy_from_slice(&(bytes as u32).to_le_bytes());
    wav
}

fn send_request(
    server: SocketAddrV4,
    pcm: &[u8],
    mut write: impl FnMut(&[u8]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let wav = wav_header(pcm.len());
    let form = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n\
         --{BOUNDARY}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nauto\r\n\
         --{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    let end = format!("\r\n--{BOUNDARY}--\r\n");
    let length = form.len() + wav.len() + pcm.len() + end.len();
    let headers = format!(
        "POST /inference HTTP/1.0\r\nHost: {server}\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}\r\nContent-Length: {length}\r\n\r\n"
    );
    for part in [
        headers.as_bytes(),
        form.as_bytes(),
        &wav,
        pcm,
        end.as_bytes(),
    ] {
        write(part)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Transcript {
    text: String,
}

// HTTP/1.0 + Connection: close permits a response with or without Content-Length.
fn response(bytes: &[u8], eof: bool) -> Result<Option<CString>, Failure> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut http = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(offset) = http.parse(bytes).map_err(|_| INVALID)? else {
        return if eof { Err(INVALID) } else { Ok(None) };
    };
    if http.code != Some(200) {
        return Err("Whisper rejected the recording. Check the server on your Mac.");
    }
    let body = &bytes[offset..];
    if http
        .headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("Transfer-Encoding"))
    {
        return Err(INVALID);
    }
    if let Some(h) = http
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("Content-Length"))
    {
        let len: usize = core::str::from_utf8(h.value)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or(INVALID)?;
        if len > MAX_RESPONSE - offset || body.len() > len {
            return Err(INVALID);
        }
        if body.len() < len {
            return if eof { Err(INVALID) } else { Ok(None) };
        }
    } else if !eof {
        return Ok(None);
    }
    let result: Transcript = serde_json::from_slice(body).map_err(|_| INVALID)?;
    let text = result.text.trim();
    if text.is_empty() {
        return Err("No speech detected. Hold AI and try again.");
    }
    CString::new(text).map(Some).map_err(|_| INVALID)
}

type Handle = *mut c_void;
unsafe extern "C" {
    fn esp_transport_tcp_init() -> Handle;
    fn esp_transport_connect(
        t: Handle,
        host: *const c_char,
        port: c_int,
        timeout_ms: c_int,
    ) -> c_int;
    fn esp_transport_write(t: Handle, data: *const u8, len: c_int, timeout_ms: c_int) -> c_int;
    fn esp_transport_read(t: Handle, buf: *mut u8, len: c_int, timeout_ms: c_int) -> c_int;
    fn esp_transport_destroy(t: Handle) -> c_int;
    fn esp_timer_get_time() -> i64;
}

struct Connection(Handle);
impl Drop for Connection {
    fn drop(&mut self) {
        unsafe {
            esp_transport_destroy(self.0);
        }
    }
}

pub(super) fn transcribe(
    server: SocketAddrV4,
    pcm: &[u8],
    cancelled: impl Fn() -> bool,
) -> Result<CString, Failure> {
    let host = CString::new(format!("{}", server.ip())).unwrap();
    let tcp = unsafe { esp_transport_tcp_init() };
    if tcp.is_null() {
        return Err(UNAVAILABLE);
    }
    let connection = Connection(tcp);
    if unsafe { esp_transport_connect(connection.0, host.as_ptr(), server.port().into(), 4_000) }
        != 0
    {
        return Err(UNAVAILABLE);
    }
    let deadline = unsafe { esp_timer_get_time() } + 60_000_000;
    let check = || {
        if cancelled() {
            Err("Cancelled")
        } else if unsafe { esp_timer_get_time() } >= deadline {
            Err("Whisper timed out. Try again.")
        } else {
            Ok(())
        }
    };
    send_request(server, pcm, |mut part| {
        while !part.is_empty() {
            check()?;
            let sent = unsafe {
                esp_transport_write(
                    connection.0,
                    part.as_ptr(),
                    part.len().min(4096) as c_int,
                    2000,
                )
            };
            if sent <= 0 {
                return Err(UNAVAILABLE);
            }
            part = &part[sent as usize..];
        }
        Ok(())
    })?;
    let mut bytes = Vec::new();
    let mut buf = [0; 768];
    loop {
        check()?;
        let n =
            unsafe { esp_transport_read(connection.0, buf.as_mut_ptr(), buf.len() as c_int, 300) };
        match n {
            0 => continue,                                       // poll timeout
            -1 => return response(&bytes, true)?.ok_or(INVALID), // orderly FIN
            n if n < 0 => return Err(UNAVAILABLE),
            _ => {
                if bytes.len() + n as usize > MAX_RESPONSE {
                    return Err(INVALID);
                }
                bytes.extend_from_slice(&buf[..n as usize]);
                if let Some(text) = response(&bytes, false)? {
                    return Ok(text);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_a_mono_wav_with_the_exact_multipart_length() {
        let mut request = Vec::new();
        let pcm = [0, 1, 0xfe, 0xff];
        send_request("192.168.1.20:8080".parse().unwrap(), &pcm, |part| {
            request.extend_from_slice(part);
            Ok(())
        })
        .unwrap();
        let mut headers = [httparse::EMPTY_HEADER; 8];
        let mut http = httparse::Request::new(&mut headers);
        let start = http.parse(&request).unwrap().unwrap();
        assert_eq!((http.method, http.path), (Some("POST"), Some("/inference")));
        let body = &request[start..];
        assert!(http.headers.iter().any(|h| h.name == "Content-Length" && h.value == body.len().to_string().as_bytes()));
        let wav = body.windows(4).position(|s| s == b"RIFF").unwrap();
        assert_eq!(&body[wav + 8..wav + 16], b"WAVEfmt ");
        assert_eq!(&body[wav + 20..wav + 24], &[1, 0, 1, 0]);
        assert_eq!(&body[wav + 24..wav + 28], &16_000u32.to_le_bytes());
        assert_eq!(&body[wav + 32..wav + 36], &[2, 0, 16, 0]);
        assert_eq!(&body[wav + 40..wav + 44], &4u32.to_le_bytes());
        assert_eq!(&body[wav + 44..wav + 48], &pcm);
        assert_eq!(
            &body[wav + 48..],
            format!("\r\n--{BOUNDARY}--\r\n").as_bytes()
        );
    }

    #[test]
    fn waits_for_complete_utf8_transcript_and_rejects_truncated_or_empty_replies() {
        let body = r#"{"text":"  Ačiū, Mosaic!\n"}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let bytes = reply.as_bytes();
        for split in 0..bytes.len() {
            assert!(response(&bytes[..split], false).unwrap().is_none());
            assert!(response(&bytes[..split], true).is_err());
        }
        assert_eq!(
            response(bytes, false).unwrap().unwrap().to_str().unwrap(),
            "Ačiū, Mosaic!"
        );
        let reply = format!("HTTP/1.0 200 OK\r\n\r\n{body}");
        assert!(response(reply.as_bytes(), false).unwrap().is_none());
        assert!(response(reply.as_bytes(), true).unwrap().is_some());
        for invalid in [
            b"HTTP/1.0 503 Busy\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n",
            b"HTTP/1.0 200 OK\r\n\r\n{\"text\":\"  \"}",
            b"HTTP/1.0 200 OK\r\n\r\n{}",
        ] {
            assert!(response(invalid, true).is_err());
        }
    }
}
