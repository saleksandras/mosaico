use crate::{device::seconds, tls::Tls, whisper::Failure};
use alloc::{format, string::String, vec::Vec};
use core::ffi::CStr;
use serde::Deserialize;

const HOST: &CStr = c"api.openai.com";
const NETWORK: Failure = "Could not reach OpenAI. Check Wi-Fi and internet access.";
const INTERRUPTED: Failure = "The answer was interrupted.";
const INVALID: Failure = "Unexpected reply from OpenAI.";
const MAX_ANSWER: usize = 8192;
const MAX_EVENT: usize = 32 * 1024;

pub(super) fn answer(
    question: &str,
    key: &CStr,
    cancelled: impl Fn() -> bool,
    answer: &mut String,
    update: impl FnMut(&str),
) -> Result<(), Failure> {
    let deadline = seconds() + 75;
    let check = || {
        if cancelled() {
            Err("Cancelled")
        } else if seconds() >= deadline {
            Err("OpenAI timed out.")
        } else {
            Ok(())
        }
    };
    check()?;
    let mut tls = Tls::connect(HOST).ok_or(NETWORK)?;
    let body = serde_json::to_vec(&serde_json::json!({
        "model": "gpt-6.2-sol",
        "reasoning": { "effort": "low" },
        "instructions": "Answer the user in their language. Use a few short sentences in plain text, suitable for a small screen and for reading aloud.",
        "input": question,
        "stream": true,
        "store": false,
        "max_output_tokens": 1024
    })).map_err(|_| INVALID)?;
    let headers = format!(
        "\r\nContent-Type: application/json\r\nAccept: text/event-stream\r\nAccept-Encoding: identity\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    for mut bytes in [
        b"POST /v1/responses HTTP/1.1\r\nHost: api.openai.com\r\nAuthorization: Bearer ".as_slice(),
        key.to_bytes(),
        headers.as_bytes(),
        &body,
    ] {
        while !bytes.is_empty() {
            check()?;
            let n = tls.write(bytes, 2000);
            if n <= 0 {
                return Err(NETWORK);
            }
            bytes = &bytes[n as usize..];
        }
    }
    read_answer(
        |buf| loop {
            check()?;
            match tls.read(buf, 400) {
                0 => continue,      // ESP transport poll timeout
                -1 => return Ok(0), // peer closed
                n if n < 0 => return Err(INTERRUPTED),
                n => return Ok(n as usize),
            }
        },
        answer,
        update,
        |data| crate::usage::record(crate::usage::Model::Sol, data),
    )
}

// Read across arbitrary TLS record, HTTP chunk and UTF-8 boundaries. Retain only
// the current event and the short answer, even on a long-lived connection.
struct Reader<F> {
    read: F,
    buf: [u8; 1024],
    pos: usize,
    len: usize,
}

impl<F: FnMut(&mut [u8]) -> Result<usize, Failure>> Reader<F> {
    fn byte(&mut self) -> Result<u8, Failure> {
        if self.pos == self.len {
            self.len = (self.read)(&mut self.buf)?;
            self.pos = 0;
            if self.len == 0 {
                return Err(INTERRUPTED);
            }
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn headers(&mut self) -> Result<Body, Failure> {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            if bytes.len() == 16 * 1024 {
                return Err(INVALID);
            }
            bytes.push(self.byte()?);
        }
        let mut fields = [httparse::EMPTY_HEADER; 64];
        let mut http = httparse::Response::new(&mut fields);
        http.parse(&bytes).map_err(|_| INVALID)?;
        match http.code {
            Some(200) => (),
            Some(401 | 403) => {
                return Err("OpenAI denied access. Check the API key and its permissions.");
            }
            Some(429) => return Err("OpenAI limit reached. Check API credits or try later."),
            Some(404) => return Err("This API project cannot access the configured model."),
            Some(500..=599) => return Err("OpenAI is temporarily unavailable."),
            _ => return Err("OpenAI could not accept this question."),
        }
        if let Some(h) = http
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("transfer-encoding"))
        {
            return if h.value.eq_ignore_ascii_case(b"chunked") {
                Ok(Body::Chunked {
                    left: 0,
                    first: true,
                })
            } else {
                Err(INVALID)
            };
        }
        let length = http
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("content-length"))
            .map(|h| {
                core::str::from_utf8(h.value)
                    .ok()
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .ok_or(INVALID)
            })
            .transpose()?;
        Ok(Body::Plain(length))
    }

    fn body_byte(&mut self, body: &mut Body) -> Result<u8, Failure> {
        match body {
            Body::Plain(Some(remaining)) => {
                *remaining = remaining.checked_sub(1).ok_or(INTERRUPTED)?;
            }
            Body::Plain(None) => (),
            Body::Chunked { left, first } => {
                if *left == 0 {
                    if !*first && [self.byte()?, self.byte()?] != *b"\r\n" {
                        return Err(INVALID);
                    }
                    *first = false;
                    let mut line = [0; 128];
                    let mut n = 0;
                    loop {
                        if n == line.len() {
                            return Err(INVALID);
                        }
                        line[n] = self.byte()?;
                        n += 1;
                        if line[n - 1] == b'\n' {
                            break;
                        }
                    }
                    let httparse::Status::Complete((used, size)) =
                        httparse::parse_chunk_size(&line[..n]).map_err(|_| INVALID)?
                    else {
                        return Err(INVALID);
                    };
                    if used != n {
                        return Err(INVALID);
                    }
                    if size == 0 {
                        return Err(INTERRUPTED);
                    }
                    *left = size;
                }
                *left -= 1;
            }
        }
        self.byte()
    }
}

enum Body {
    Plain(Option<usize>),
    Chunked { left: u64, first: bool },
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    delta: Option<String>,
}

fn read_answer(
    read: impl FnMut(&mut [u8]) -> Result<usize, Failure>,
    answer: &mut String,
    mut update: impl FnMut(&str),
    meter: impl FnOnce(&[u8]),
) -> Result<(), Failure> {
    let mut reader = Reader {
        read,
        buf: [0; 1024],
        pos: 0,
        len: 0,
    };
    let mut body = reader.headers()?;
    let mut line = Vec::new();
    let mut data = Vec::new();
    loop {
        let byte = reader.body_byte(&mut body)?;
        if byte != b'\n' {
            if line.len() == MAX_EVENT {
                return Err(INVALID);
            }
            line.push(byte);
            continue;
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.is_empty() && !data.is_empty() {
            let event: Event = serde_json::from_slice(&data).map_err(|_| INVALID)?;
            match event.kind {
                "response.output_text.delta" | "response.refusal.delta" => {
                    let delta = event.delta.ok_or(INVALID)?;
                    if answer.len() + delta.len() > MAX_ANSWER || delta.contains('\0') {
                        return Err("OpenAI returned an unsupported answer.");
                    }
                    answer.push_str(&delta);
                    update(answer);
                }
                "response.completed" | "response.incomplete" => {
                    meter(&data);
                    return if event.kind == "response.incomplete" {
                        Err("OpenAI stopped before finishing the answer.")
                    } else if answer.trim().is_empty() {
                        Err("OpenAI returned an empty answer.")
                    } else {
                        Ok(())
                    };
                }
                "error" | "response.failed" => return Err("OpenAI could not finish the answer."),
                _ => (),
            }
            data.clear();
        } else if let Some(value) = line.strip_prefix(b"data:") {
            let value = value.strip_prefix(b" ").unwrap_or(value);
            if data.len() + value.len() + 1 > MAX_EVENT {
                return Err(INVALID);
            }
            data.extend_from_slice(value);
            data.push(b'\n');
        }
        line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn decode(
        mut wire: &[u8],
        fragment: usize,
        mut update: impl FnMut(&str),
    ) -> Result<String, Failure> {
        let mut answer = String::new();
        read_answer(
            |buf| {
                let n = buf.len().min(fragment);
                wire.read(&mut buf[..n]).map_err(|_| INTERRUPTED)
            },
            &mut answer,
            |text| update(text),
            |_| {},
        )?;
        Ok(answer)
    }

    #[test]
    fn streams_split_utf8_text_before_the_completion_event() {
        let events = concat!(
            ": heartbeat\r\n\r\n",
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"reasoning\"}}\n\n",
            "event: response.output_text.delta\r\n",
            "data: {\"type\":\"response.output_text.delta\",\r\n",
            "data: \"delta\":\"Ačiū\"}\r\n\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"!\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{}}\n\n"
        );
        let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for part in events.as_bytes().chunks(3) {
            chunked.extend_from_slice(format!("{:x};ext=value\r\n", part.len()).as_bytes());
            chunked.extend_from_slice(part);
            chunked.extend_from_slice(b"\r\n");
        }
        chunked.extend_from_slice(b"0\r\n\r\n");
        for wire in [
            chunked,
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{events}",
                events.len()
            )
            .into_bytes(),
            format!("HTTP/1.0 200 OK\r\n\r\n{events}").into_bytes(),
        ] {
            for fragment in [1, 5, 1024] {
                let mut updates = Vec::new();
                let answer = decode(&wire, fragment, |s| updates.push(String::from(s))).unwrap();
                assert_eq!(updates, ["Ačiū", "Ačiū!"]);
                assert_eq!(answer, "Ačiū!");
            }
        }
        let interrupted = b"HTTP/1.1 200 OK\r\n\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"part\"}\n\n";
        let mut received = false;
        assert_eq!(
            decode(interrupted, 2, |s| received = s == "part"),
            Err(INTERRUPTED)
        );
        assert!(received);
    }

    #[test]
    fn detects_access_quota_and_stream_errors_without_displaying_server_payloads() {
        for (code, message) in [
            (401, "API key"),
            (403, "permissions"),
            (429, "credits"),
            (503, "unavailable"),
        ] {
            let wire = format!("HTTP/1.1 {code} Error\r\n\r\n");
            assert!(
                decode(wire.as_bytes(), 8, |_| panic!())
                    .unwrap_err()
                    .contains(message)
            );
        }
        for kind in [
            "response.incomplete",
            "response.failed",
            "error",
            "response.completed",
        ] {
            let wire = format!("HTTP/1.1 200 OK\r\n\r\ndata: {{\"type\":\"{kind}\"}}\n\n");
            assert!(decode(wire.as_bytes(), 1, |_| panic!()).is_err());
        }
    }
}
