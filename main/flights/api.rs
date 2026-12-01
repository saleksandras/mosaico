use super::{Plane, read_states, settings::Config};
use crate::device::seconds;
use alloc::{format, vec::Vec};
use core::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

const HOST: &core::ffi::CStr = c"opensky-network.org";
const MAX_RESPONSE: usize = 128 * 1024;
pub(super) const NETWORK: &str = "Could not reach OpenSky. Retrying.";
pub(super) const RATE_LIMIT_MESSAGE: &str =
    "OpenSky rate limit reached. Checks resume automatically.";
const INVALID: &str = "Incomplete OpenSky response. Retrying.";

type Handle = *mut c_void;
unsafe extern "C" {
    fn esp_transport_ssl_init() -> Handle;
    fn esp_crt_bundle_attach(conf: Handle) -> c_int;
    fn esp_transport_ssl_crt_bundle_attach(
        t: Handle,
        attach: unsafe extern "C" fn(Handle) -> c_int,
    );
    fn esp_transport_connect(t: Handle, host: *const c_char, port: c_int, timeout: c_int) -> c_int;
    fn esp_transport_read(t: Handle, buf: *mut u8, size: c_int, timeout: c_int) -> c_int;
    fn esp_transport_write(t: Handle, buf: *const u8, size: c_int, timeout: c_int) -> c_int;
    fn esp_transport_destroy(t: Handle) -> c_int;
    fn time(out: *mut i64) -> i64;
}
pub(super) fn utc() -> i64 {
    unsafe { time(ptr::null_mut()) }
}

struct Tls(Handle);
impl Drop for Tls {
    fn drop(&mut self) {
        unsafe {
            esp_transport_destroy(self.0);
        }
    }
}

pub(super) struct Failure {
    pub message: &'static str,
    pub retry_secs: i64,
    pub status: Option<u16>,
}
impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self {
            message,
            retry_secs: 90,
            status: None,
        }
    }
}

fn response(bytes: &[u8], eof: bool) -> Result<Option<Vec<u8>>, Failure> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut http = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(offset) = http.parse(bytes).map_err(|_| INVALID)? else {
        return if eof || bytes.len() > 12_288 {
            Err(INVALID.into())
        } else {
            Ok(None)
        };
    };
    let header = |name: &str| {
        http.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
    };
    match http.code {
        Some(200) => (),
        Some(401 | 403) => {
            return Err(Failure {
                message: "OpenSky denied access from this network. Retrying later.",
                retry_secs: 3600,
                status: http.code,
            });
        }
        Some(429) => {
            let retry = ["X-Rate-Limit-Retry-After-Seconds", "Retry-After"]
                .iter()
                .filter_map(|key| {
                    core::str::from_utf8(header(key)?)
                        .ok()?
                        .trim()
                        .parse::<u32>()
                        .ok()
                })
                .max()
                .unwrap_or(3600);
            return Err(Failure {
                message: RATE_LIMIT_MESSAGE,
                retry_secs: i64::from(retry.max(1)),
                status: http.code,
            });
        }
        _ => {
            return Err(Failure {
                status: http.code,
                .."OpenSky request failed. Retrying.".into()
            });
        }
    }
    let body = &bytes[offset..];
    if let Some(encoding) = header("Transfer-Encoding") {
        if !encoding.eq_ignore_ascii_case(b"chunked") {
            return Err(INVALID.into());
        }
        // Decode when the terminal chunk and any trailers have arrived.
        if !body.ends_with(b"\r\n\r\n") && !eof {
            return Ok(None);
        }
        let mut rest = body;
        let mut out = Vec::new();
        while let Ok(httparse::Status::Complete((n, size))) = httparse::parse_chunk_size(rest) {
            rest = &rest[n..];
            if size == 0 {
                let mut trailers = [httparse::EMPTY_HEADER; 16];
                match httparse::parse_headers(rest, &mut trailers).map_err(|_| INVALID)? {
                    httparse::Status::Complete((used, _)) if used == rest.len() => {
                        return Ok(Some(out));
                    }
                    httparse::Status::Complete(_) => return Err(INVALID.into()),
                    httparse::Status::Partial => break,
                }
            }
            let size = usize::try_from(size)
                .ok()
                .filter(|&n| n <= MAX_RESPONSE)
                .ok_or(INVALID)?;
            if rest.len() < size + 2 {
                break;
            }
            if rest.get(size..size + 2) != Some(b"\r\n") {
                return Err(INVALID.into());
            }
            out.extend_from_slice(&rest[..size]);
            rest = &rest[size + 2..];
        }
    } else if let Some(length) = header("Content-Length") {
        let size: usize = core::str::from_utf8(length)
            .ok()
            .and_then(|n| n.parse().ok())
            .ok_or(INVALID)?;
        if size > MAX_RESPONSE || body.len() > size {
            return Err(INVALID.into());
        }
        if body.len() == size {
            return Ok(Some(body.into()));
        }
    } else if eof {
        return Ok(Some(body.into()));
    }
    if eof { Err(INVALID.into()) } else { Ok(None) }
}

pub(super) fn get(host: &CStr, path: &str, limit: usize) -> Result<Vec<u8>, Failure> {
    let handle = unsafe { esp_transport_ssl_init() };
    if handle.is_null() {
        return Err(NETWORK.into());
    }
    let tls = Tls(handle);
    unsafe {
        esp_transport_ssl_crt_bundle_attach(tls.0, esp_crt_bundle_attach);
        if esp_transport_connect(tls.0, host.as_ptr(), 443, 8000) != 0 {
            return Err(NETWORK.into());
        }
    }
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        host.to_str().expect("ASCII API hostname")
    );
    let mut data = request.as_bytes();
    let deadline = seconds() + 12;
    while !data.is_empty() && seconds() < deadline {
        let n = unsafe { esp_transport_write(tls.0, data.as_ptr(), data.len() as i32, 2000) };
        if n <= 0 {
            return Err(NETWORK.into());
        }
        data = &data[n as usize..];
    }
    let mut bytes = Vec::new();
    let mut buf = [0; 2048];
    while seconds() < deadline {
        let n = unsafe { esp_transport_read(tls.0, buf.as_mut_ptr(), buf.len() as i32, 1000) };
        if n < -1 {
            return Err(NETWORK.into());
        }
        if n == 0 {
            continue;
        }
        if n > 0 {
            if bytes.len() + n as usize > limit {
                return Err(INVALID.into());
            }
            bytes.extend_from_slice(&buf[..n as usize]);
        }
        if let Some(body) = response(&bytes, n == -1)? {
            return Ok(body);
        }
    }
    Err(NETWORK.into())
}

pub(super) fn fetch(config: &Config) -> Result<Vec<Plane>, Failure> {
    let mut nearby = Vec::new();
    for bounds in config.location.bounds(config.radius) {
        let path = format!("/api/states/all?{bounds}&extended=1");
        let bytes = get(HOST, &path, MAX_RESPONSE)?;
        nearby.extend(read_states(&bytes, config.location, config.radius, utc()).ok_or(INVALID)?);
    }
    // A plane can cross the date line between the two requests. Keep its newest position.
    nearby.sort_unstable_by(|a, b| a.icao24.cmp(&b.icao24).then(b.expires.cmp(&a.expires)));
    nearby.dedup_by(|a, b| a.icao24 == b.icao24);
    nearby.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance));
    Ok(nearby)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_and_chunked_responses_and_quota() {
        for wire in [
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
        ] {
            for i in 0..wire.len() {
                assert!(matches!(response(&wire.as_bytes()[..i], false), Ok(None)));
            }
            assert_eq!(
                response(wire.as_bytes(), false).ok().flatten().as_deref(),
                Some(&b"{}"[..])
            );
            assert!(response(&wire.as_bytes()[..wire.len() - 1], true).is_err());
        }
        assert_eq!(
            response(b"HTTP/1.1 429 Limited\r\nX-Rate-Limit-Retry-After-Seconds: 700\r\nRetry-After: 60\r\n\r\n", true)
                .err()
                .unwrap()
                .retry_secs,
            700
        );
    }
}
