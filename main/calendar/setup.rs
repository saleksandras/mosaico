// One temporary HTTP listener on the station address for each on-device pairing session.
use super::{
    Feed, download, seconds, spawn,
    ui::{Calendar, with_display},
    vTaskDelete,
};
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use chrono::NaiveDate;
use core::{
    ffi::{c_char, c_int, c_void},
    net::Ipv4Addr,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

const PAGE_HEADER: &str = r#"<!doctype html><html lang="en"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Add calendar to Mosaic</title>
<style>body{font:18px system-ui;max-width:28rem;margin:3rem auto;padding:0 1rem}label,input{display:block}input,button{font:inherit;padding:.65rem;box-sizing:border-box}input{width:100%;margin:.3rem 0 1rem}</style>
<h1>Add calendar to Mosaic</h1>"#;
const FORM: &str = r#"<form method="post" autocomplete="off">
<label>Calendar name<input name="name" maxlength="24" required placeholder="Personal"></label>
<label>Google Calendar iCal address<input name="url" type="password" maxlength="768" required spellcheck="false" autocapitalize="none" aria-describedby="hint"></label>
<p id="hint">Use the secret address for a private calendar or the public address for a calendar already shared publicly.</p>
<button>Add calendar</button></form></html>"#;

#[repr(C)]
struct Address {
    len: u8,
    family: u8,
    port: u16,
    ip: [u8; 4],
    padding: [u8; 8],
}
#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    returned: i16,
}
unsafe extern "C" {
    fn esp_netif_get_handle_from_ifkey(key: *const c_char) -> *mut c_void;
    fn esp_netif_get_ip_info(netif: *mut c_void, info: *mut [u32; 3]) -> c_int;
    fn esp_random() -> u32;
    fn lwip_socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn lwip_bind(fd: c_int, addr: *const Address, len: u32) -> c_int;
    fn lwip_getsockname(fd: c_int, addr: *mut Address, len: *mut u32) -> c_int;
    fn lwip_listen(fd: c_int, backlog: c_int) -> c_int;
    fn lwip_accept(fd: c_int, addr: *mut Address, len: *mut u32) -> c_int;
    fn lwip_poll(fds: *mut PollFd, count: u32, timeout: c_int) -> c_int;
    fn lwip_recv(fd: c_int, buf: *mut u8, size: usize, flags: c_int) -> isize;
    fn lwip_send(fd: c_int, buf: *const u8, size: usize, flags: c_int) -> isize;
    fn lwip_close(fd: c_int) -> c_int;
}

struct Socket(c_int);
impl Drop for Socket {
    fn drop(&mut self) {
        unsafe {
            lwip_close(self.0);
        }
    }
}
impl Socket {
    fn ready(&self, events: i16) -> bool {
        let mut p = PollFd {
            fd: self.0,
            events,
            returned: 0,
        };
        unsafe { lwip_poll(&mut p, 1, 250) > 0 && p.returned & events != 0 }
    }
    fn bind() -> Option<(Self, String)> {
        let mut info = [0; 3];
        let netif = unsafe { esp_netif_get_handle_from_ifkey(c"WIFI_STA_DEF".as_ptr()) };
        if netif.is_null()
            || unsafe { esp_netif_get_ip_info(netif, &mut info) } != 0
            || info[0] == 0
        {
            return None;
        }
        let ip = info[0].to_ne_bytes();
        let mut len = size_of::<Address>() as u32;
        let mut addr = Address {
            len: len as u8,
            family: 2,
            port: 0,
            ip,
            padding: [0; 8],
        };
        let fd = unsafe { lwip_socket(2, 1, 0) };
        if fd < 0 {
            return None;
        }
        let socket = Self(fd);
        if unsafe {
            lwip_bind(fd, &addr, len) != 0
                || lwip_listen(fd, 2) != 0
                || lwip_getsockname(fd, &mut addr, &mut len) != 0
        } {
            return None;
        }
        Some((
            socket,
            format!("{}:{}", Ipv4Addr::from(ip), u16::from_be(addr.port)),
        ))
    }
    fn reply(&self, status: &str, kind: &str, body: &str) {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let mut bytes = response.as_bytes();
        let deadline = seconds() + 3;
        while !bytes.is_empty() && seconds() < deadline {
            if !self.ready(8) {
                continue;
            }
            let n = unsafe { lwip_send(self.0, bytes.as_ptr(), bytes.len(), 8) };
            if n <= 0 {
                break;
            }
            bytes = &bytes[n as usize..];
        }
    }
    fn form(&self, status: &str, error: Option<&'static str>) {
        // Only fixed firmware messages are rendered. Feed URLs are never echoed back.
        let alert = error
            .map(|msg| format!("<p role=\"alert\">{msg}</p>"))
            .unwrap_or_default();
        self.reply(status, "text/html", &format!("{PAGE_HEADER}{alert}{FORM}"));
    }
}

pub(super) struct Session {
    pub url: String,
    pub expires: i64,
    pub closed: AtomicBool,
}
struct Server {
    listener: Socket,
    host: String,
    path: String,
    session: Arc<Session>,
    ui: *mut Calendar,
    day: NaiveDate,
}
pub(super) fn start(ui: *mut Calendar, day: NaiveDate) -> Option<Arc<Session>> {
    let (listener, host) = Socket::bind()?;
    let path = format!("/{:08x}{:08x}", unsafe { esp_random() }, unsafe {
        esp_random()
    });
    let session = Arc::new(Session {
        url: format!("http://{host}{path}"),
        expires: seconds() + 300,
        closed: AtomicBool::new(false),
    });
    let server = Server {
        listener,
        host,
        path,
        session: session.clone(),
        ui,
        day,
    };
    spawn(server, serve).then_some(session)
}
fn decode(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut iter = s.bytes();
    while let Some(b) = iter.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let high = char::from(iter.next()?).to_digit(16)?;
                let low = char::from(iter.next()?).to_digit(16)?;
                (high * 16 + low) as u8
            }
            _ => b,
        });
    }
    String::from_utf8(out).ok()
}
fn form(data: &[u8]) -> Result<Feed, &'static str> {
    const INVALID_FORM: &str =
        "Could not read the submitted form. Enter the name and paste the iCal address again.";
    let (mut name, mut url) = (None, None);
    for field in core::str::from_utf8(data)
        .map_err(|_| INVALID_FORM)?
        .split('&')
    {
        let (key, v) = field.split_once('=').ok_or(INVALID_FORM)?;
        match key {
            "name" if name.is_none() => name = Some(decode(v).ok_or(INVALID_FORM)?),
            "url" if url.is_none() => url = Some(decode(v).ok_or(INVALID_FORM)?),
            _ => return Err(INVALID_FORM),
        }
    }
    Feed::new(
        name.as_deref().unwrap_or_default(),
        url.as_deref().unwrap_or_default(),
    )
}

enum Request {
    Page,
    Submit(Result<Feed, &'static str>),
}
fn request(data: &[u8], host: &str, path: &str) -> Result<Option<Request>, &'static str> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut headers);
    let httparse::Status::Complete(n) = req.parse(data).map_err(|_| "Invalid request.")? else {
        return Ok(None);
    };
    let header = |name: &str| {
        req.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
    };
    if req.path != Some(path) || header("Host") != Some(host.as_bytes()) {
        return Err("Open the current address shown on Mosaic.");
    }
    match req.method {
        Some("GET") => Ok(Some(Request::Page)),
        Some("POST") => {
            if header("Transfer-Encoding").is_some()
                || header("Content-Type") != Some(b"application/x-www-form-urlencoded")
                || header("Origin")
                    .is_some_and(|s| s.strip_prefix(b"http://") != Some(host.as_bytes()))
            {
                return Err("Use the form on Mosaic.");
            }
            let size = header("Content-Length")
                .and_then(|v| core::str::from_utf8(v).ok())
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n <= 3072)
                .ok_or("Invalid form length.")?;
            if data.len() < n + size {
                return Ok(None);
            }
            Ok(Some(Request::Submit(form(&data[n..n + size]))))
        }
        _ => Err("Use the form on Mosaic."),
    }
}
impl Server {
    fn active(&self) -> bool {
        seconds() < self.session.expires && !self.session.closed.load(Ordering::Acquire)
    }
    fn handle(&self, socket: Socket) {
        let mut buf = vec![0; 6144];
        let mut used = 0;
        let deadline = seconds() + 6;
        while self.active() && seconds() < deadline && used < buf.len() {
            if !socket.ready(1) {
                continue;
            }
            let n = unsafe { lwip_recv(socket.0, buf[used..].as_mut_ptr(), buf.len() - used, 8) };
            if n <= 0 {
                break;
            }
            used += n as usize;
            match request(&buf[..used], &self.host, &self.path) {
                Ok(None) => continue,
                Ok(Some(Request::Page)) => socket.form("200 OK", None),
                Err(msg) => socket.reply("400 Bad Request", "text/plain", msg),
                Ok(Some(Request::Submit(Err(msg)))) => {
                    socket.form("422 Unprocessable Content", Some(msg))
                }
                Ok(Some(Request::Submit(Ok(f)))) => {
                    let result = download(&f, self.day).and_then(|agenda| {
                        // Recheck the session under the display lock before saving it.
                        unsafe {
                            with_display(self.ui, |ui| {
                                if !self.active() {
                                    return Err("Setup closed. Start again on Mosaic.");
                                }
                                ui.connect(f, self.day, agenda)?;
                                self.session.closed.store(true, Ordering::Release);
                                Ok(())
                            })
                        }
                        .unwrap_or(Err("Display busy. Try again."))
                    });
                    match result {
                        Ok(()) => socket.reply(
                            "200 OK",
                            "text/plain",
                            "Calendar connected. You can close this page and return to Mosaic.",
                        ),
                        Err(msg) if self.active() => {
                            socket.form("422 Unprocessable Content", Some(msg))
                        }
                        Err(msg) => socket.reply("422 Unprocessable Content", "text/plain", msg),
                    }
                }
            }
            break;
        }
    }
    fn run(&self) {
        while self.active() {
            if !self.listener.ready(1) {
                continue;
            }
            let fd = unsafe { lwip_accept(self.listener.0, ptr::null_mut(), ptr::null_mut()) };
            if fd >= 0 {
                self.handle(Socket(fd));
            }
        }
    }
}
extern "C" fn serve(arg: *mut c_void) {
    let server = unsafe { Box::from_raw(arg.cast::<Server>()) };
    server.run();
    drop(server);
    unsafe { vTaskDelete(ptr::null_mut()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fragmented_browser_form_and_validates_pairing_address() {
        let host = "192.168.1.42:50000";
        let path = "/0123456789abcdef";
        let body = "name=My+calendar&url=https%3A%2F%2Fcalendar.google.com%2Fcalendar%2Fical%2Fuser%2540gmail.com%2Fprivate-abc%2Fbasic.ics";
        let post = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        for i in 0..post.len() {
            assert!(matches!(
                request(&post.as_bytes()[..i], host, path),
                Ok(None)
            ));
        }
        let Ok(Some(Request::Submit(Ok(f)))) = request(post.as_bytes(), host, path) else {
            panic!()
        };
        assert_eq!(f.name, "My calendar");
        assert!(f.url.contains("user%40gmail.com/private-abc/"));
        assert!(request(post.as_bytes(), host, "/expired").is_err());
        assert!(request(post.as_bytes(), "some-other-host", path).is_err());
        let other_origin = post.replace(
            &format!("Origin: http://{host}"),
            "Origin: http://other-host",
        );
        assert!(request(other_origin.as_bytes(), host, path).is_err());
    }

    #[test]
    fn accepts_google_ical_feeds_and_distinguishes_form_errors() {
        let valid =
            "https://calendar.google.com/calendar/ical/me%40gmail.com/private-abc/basic.ics";
        assert!(Feed::new("Personal", valid).is_ok());
        let public = valid.replace("private-abc", "public");
        assert_eq!(Feed::new("Shared", &public).unwrap().url, public);
        assert_ne!(Feed::new(" ", valid).err(), Feed::new("Personal", "").err());
        for url in [
            valid.replace("private-abc", "private-"),
            valid.replace("private-abc", "public-other"),
            valid.replace("https:", "http:"),
            valid.replace(".com/", ".com.example/"),
            valid.replace("basic.ics", "basic.ics?next=x"),
        ] {
            assert!(Feed::new("Personal", &url).is_err());
        }
    }
}
