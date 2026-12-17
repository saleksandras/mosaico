// The IDF WebSocket transport logs the whole upgrade request on write failure.
// Send credentials separately over the same verified TLS transport as text replies.
use crate::{device::seconds, tls::Tls, whisper::Failure};
use alloc::{format, vec::Vec};
use base64ct::{Base64, Encoding};
use core::{
    ffi::CStr,
    sync::atomic::{AtomicBool, Ordering},
};

const CLOSED: Failure = "Voice connection interrupted. Hold AI to try again.";
const INVALID: Failure = "Invalid voice connection.";
const MAX_MESSAGE: usize = 256 * 1024;
const MAX_HEADER: usize = 16 * 1024;

unsafe extern "C" {
    fn esp_fill_random(buf: *mut u8, size: usize);
    fn esp_crypto_sha1(input: *const u8, size: usize, output: *mut u8) -> i32;
}

pub(super) trait Wire {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure>;
    fn write(&mut self, buf: &[u8]) -> Result<(), Failure>;
    fn mask(&self) -> [u8; 4];
}

pub(super) struct Connection<'a> {
    tls: Tls,
    cancelled: &'a AtomicBool,
    deadline: i64,
}

impl Connection<'_> {
    fn check(&self) -> Result<(), Failure> {
        if self.cancelled.load(Ordering::Relaxed) {
            Err("Cancelled")
        } else if seconds() >= self.deadline {
            Err("Realtime voice timed out.")
        } else {
            Ok(())
        }
    }
}

impl Wire for Connection<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
        loop {
            self.check()?;
            match self.tls.read(buf, 200) {
                0 => continue,
                n if n > 0 => return Ok(n as usize),
                _ => return Err(CLOSED),
            }
        }
    }
    fn write(&mut self, mut buf: &[u8]) -> Result<(), Failure> {
        while !buf.is_empty() {
            self.check()?;
            let n = self.tls.write(buf, 2000);
            if n <= 0 {
                return Err(CLOSED);
            }
            buf = &buf[n as usize..];
        }
        Ok(())
    }
    fn mask(&self) -> [u8; 4] {
        let mut mask = [0; 4];
        unsafe { esp_fill_random(mask.as_mut_ptr(), mask.len()) };
        mask
    }
}

pub(super) struct Socket<T> {
    wire: T,
    pending: Vec<u8>,
    pos: usize,
}

pub(super) fn connect<'a>(
    key: &CStr,
    cancelled: &'a AtomicBool,
) -> Result<Socket<Connection<'a>>, Failure> {
    let tls =
        Tls::connect(c"api.openai.com").ok_or("Cannot reach OpenAI. Check Wi-Fi and clock.")?;
    let mut wire = Connection {
        tls,
        cancelled,
        deadline: seconds() + 15,
    };
    let mut nonce = [0; 16];
    unsafe { esp_fill_random(nonce.as_mut_ptr(), nonce.len()) };
    let nonce = Base64::encode_string(&nonce);
    let challenge = format!("{nonce}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut digest = [0; 20];
    if unsafe { esp_crypto_sha1(challenge.as_ptr(), challenge.len(), digest.as_mut_ptr()) } != 0 {
        return Err(INVALID);
    }
    let request = format!(
        "GET /v1/realtime?model=gpt-realtime-2.1-mini HTTP/1.1\r\nHost: api.openai.com\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {nonce}\r\nAuthorization: Bearer "
    );
    wire.write(request.as_bytes())?;
    wire.write(key.to_bytes())?;
    wire.write(b"\r\n\r\n")?;
    let mut socket = Socket {
        wire,
        pending: Vec::new(),
        pos: 0,
    };
    socket.upgrade(&Base64::encode_string(&digest))?;
    socket.wire.deadline = seconds() + 90;
    Ok(socket)
}

impl<T: Wire> Socket<T> {
    fn upgrade(&mut self, expected: &str) -> Result<(), Failure> {
        let mut block = [0; 1024];
        loop {
            let n = self.wire.read(&mut block)?;
            self.pending.extend_from_slice(&block[..n]);
            if self.pending.windows(4).any(|s| s == b"\r\n\r\n") {
                break;
            }
            if self.pending.len() >= MAX_HEADER {
                return Err(INVALID);
            }
        }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut response = httparse::Response::new(&mut headers);
        let httparse::Status::Complete(end) = response.parse(&self.pending).map_err(|_| INVALID)?
        else {
            return Err(INVALID);
        };
        match response.code {
            Some(101) => (),
            Some(401 | 403) => return Err("Check your OpenAI key and Realtime access."),
            Some(429) => return Err("OpenAI limit reached. Check API credits."),
            _ => return Err("Could not start OpenAI Realtime."),
        }
        let has = |name: &str, value: &[u8]| {
            response.headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case(name)
                    && h.value
                        .split(|&b| b == b',')
                        .any(|v| v.trim_ascii().eq_ignore_ascii_case(value))
            })
        };
        if !has("Connection", b"upgrade")
            || !has("Upgrade", b"websocket")
            || !response.headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case("Sec-WebSocket-Accept")
                    && h.value == expected.as_bytes()
            })
        {
            return Err(INVALID);
        }
        self.pos = end;
        Ok(())
    }

    fn exact(&mut self, mut buf: &mut [u8]) -> Result<(), Failure> {
        let n = buf.len().min(self.pending.len() - self.pos);
        buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
        self.pos += n;
        buf = &mut buf[n..];
        while !buf.is_empty() {
            let n = self.wire.read(buf)?;
            if n == 0 {
                return Err(CLOSED);
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.frame(1, bytes)
    }

    fn frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), Failure> {
        let len = u16::try_from(payload.len()).map_err(|_| INVALID)?;
        let mut frame = Vec::with_capacity(payload.len() + 8);
        frame.push(0x80 | opcode);
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else {
            frame.push(0xfe);
            frame.extend_from_slice(&len.to_be_bytes());
        }
        let mask = self.wire.mask();
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.wire.write(&frame)
    }

    pub fn next(&mut self, message: &mut Vec<u8>) -> Result<(), Failure> {
        message.clear();
        let mut fragment = false;
        loop {
            let mut header = [0; 2];
            self.exact(&mut header)?;
            let [first, size] = header;
            let fin = first & 128 != 0;
            let op = first & 15;
            if first & 0x70 != 0 || size & 128 != 0 {
                return Err(INVALID);
            }
            if op >= 8 {
                if !fin || size > 125 {
                    return Err(INVALID);
                }
                let mut control = [0; 125];
                let data = &mut control[..size as usize];
                self.exact(data)?;
                match op {
                    9 => self.frame(10, data)?,
                    10 => (),
                    8 => return Err(CLOSED),
                    _ => return Err(INVALID),
                }
                continue;
            }
            if op != if fragment { 0 } else { 1 } {
                return Err(INVALID);
            }
            let len = match size {
                126 => {
                    let mut b = [0; 2];
                    self.exact(&mut b)?;
                    u16::from_be_bytes(b) as u64
                }
                127 => {
                    let mut b = [0; 8];
                    self.exact(&mut b)?;
                    u64::from_be_bytes(b)
                }
                n => u64::from(n),
            };
            let start = message.len();
            if len > (MAX_MESSAGE - start) as u64 {
                return Err("Voice message too large.");
            }
            message
                .try_reserve(len as usize)
                .map_err(|_| "Not enough memory for voice.")?;
            message.resize(start + len as usize, 0);
            self.exact(&mut message[start..])?;
            if fin {
                return Ok(());
            }
            fragment = true;
        }
    }
    pub fn close(&mut self) {
        let _ = self.frame(8, &1000u16.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    struct TestWire {
        input: Vec<u8>,
        output: Vec<u8>,
        step: usize,
    }
    impl Wire for TestWire {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
            let n = buf.len().min(self.input.len()).min(self.step);
            if n == 0 {
                return Err(CLOSED);
            }
            buf[..n].copy_from_slice(&self.input[..n]);
            self.input.drain(..n);
            Ok(n)
        }
        fn write(&mut self, b: &[u8]) -> Result<(), Failure> {
            self.output.extend_from_slice(b);
            Ok(())
        }
        fn mask(&self) -> [u8; 4] {
            [1, 2, 3, 4]
        }
    }
    fn socket(bytes: &[u8], step: usize) -> Socket<TestWire> {
        Socket {
            wire: TestWire {
                input: bytes.into(),
                output: Vec::new(),
                step,
            },
            pending: Vec::new(),
            pos: 0,
        }
    }

    #[test]
    fn upgrade_preserves_first_event_and_checks_the_challenge() {
        let input=b"HTTP/1.1 101 Switching Protocols\r\nConnection: keep-alive, Upgrade\r\nUPGRADE: WebSocket\r\nSec-WebSocket-Accept: Abc=\r\n\r\n\x81\x02{}";
        for step in [1, 11, 1024] {
            let mut s = socket(input, step);
            s.upgrade("Abc=").unwrap();
            let mut msg = vec![];
            s.next(&mut msg).unwrap();
            assert_eq!(msg, b"{}");
        }
        assert!(socket(input, 1024).upgrade("abc=").is_err());
        assert!(
            socket(b"HTTP/1.1 401 Unauthorized\r\n\r\n", 1024)
                .upgrade("Abc=")
                .unwrap_err()
                .contains("key")
        );
    }

    #[test]
    fn ping_between_fragments_gets_a_masked_pong() {
        let mut s = socket(b"\x01\x02he\x89\x02hi\x80\x03llo", 1);
        let mut msg = vec![];
        s.next(&mut msg).unwrap();
        assert_eq!(msg, b"hello");
        assert_eq!(s.wire.output, [0x8a, 0x82, 1, 2, 3, 4, b'h' ^ 1, b'i' ^ 2]);
    }

    #[test]
    fn client_masks_extended_frames_and_rejects_bad_server_frames() {
        let mut s = socket(&[], 1);
        s.send(&[42; 256]).unwrap();
        assert_eq!(&s.wire.output[..8], &[0x81, 0xfe, 1, 0, 1, 2, 3, 4]);
        for (i, b) in s.wire.output[8..].iter().enumerate() {
            assert_eq!(*b, 42 ^ [1, 2, 3, 4][i % 4]);
        }
        for data in [
            b"\x81\x7f\x00\x00\x00\x01\x00\x00\x00\x00".as_slice(),
            b"\x80\x00",
            b"\x81\x80",
            b"\x09\x00",
            b"\x88\x00",
            b"\x81\x04a",
        ] {
            assert!(socket(data, 1).next(&mut vec![]).is_err());
        }
    }
}
