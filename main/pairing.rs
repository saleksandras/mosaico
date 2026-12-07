// Temporary setup form served on the board's Wi-Fi address.
use crate::device::{seconds, spawn_with_stack, vTaskDelete};
use crate::{dashboard::Widget, lvgl::*, server_settings::button};
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use core::{
    ffi::{c_char, c_int, c_void},
    net::Ipv4Addr,
    ptr,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use zeroize::Zeroizing;

mod certificate;
mod https;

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

struct Socket(c_int, Option<https::Tls>);
impl Drop for Socket {
    fn drop(&mut self) {
        self.1.take();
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
        let socket = Self(fd, None);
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
        self.send_body(status, kind, "", body);
    }
    fn send_body(&self, status: &str, kind: &str, extra_headers: &str, body: &str) {
        self.send_document(status, kind, extra_headers, body, "frame-ancestors 'none'");
    }
    fn send_document(
        &self,
        status: &str,
        kind: &str,
        extra_headers: &str,
        body: &str,
        frames: &str,
    ) {
        let header = format!(
            "HTTP/1.1 {status}\r\n{extra_headers}Content-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; {frames}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let deadline = seconds() + 6;
        for mut bytes in [header.as_bytes(), body.as_bytes()] {
            while !bytes.is_empty() {
                if seconds() >= deadline {
                    return;
                }
                let chunk = &bytes[..bytes.len().min(4096)];
                let n = if let Some(tls) = &self.1 {
                    let n = tls.write(chunk);
                    if https::retry(self, n) {
                        continue;
                    }
                    n
                } else {
                    if !self.ready(8) {
                        continue;
                    }
                    unsafe { lwip_send(self.0, chunk.as_ptr(), chunk.len(), 8) }
                };
                if n <= 0 {
                    return;
                }
                bytes = &bytes[n as usize..];
            }
        }
    }

    fn form(&self, status: &str, page: &str, error: Option<&'static str>) {
        let alert = error
            .map(|msg| format!("<p role=\"alert\">{msg}</p>"))
            .unwrap_or_default();
        self.reply(status, "text/html", &format!("{page}{alert}</html>"));
    }
}
pub(crate) struct Session {
    pub url: String,
    opened: AtomicU32,
    pub closed: AtomicBool,
}
impl Session {
    pub fn active(&self) -> bool {
        let opened = self.opened.load(Ordering::Acquire);
        (seconds() as u32).wrapping_sub(opened) < 300 && !self.closed.load(Ordering::Acquire)
    }
    pub fn renew(&self) {
        self.opened.store(seconds() as u32, Ordering::Release);
    }
}
pub(crate) enum Submission {
    Csv {
        filename: &'static str,
        data: String,
    },
    Preview(String),
    Readings(String),
    Redirect(&'static str),
    Saved,
}

enum Page {
    Cached(String),
    Live,
}

type CertificateReady = Box<dyn FnOnce(&Session, Option<[u8; 32]>)>;

struct Server<F> {
    listener: Socket,
    host: String,
    path: String,
    session: Arc<Session>,
    page: Page,
    success: &'static str,
    certificate_ready: Option<CertificateReady>,
    submit: F,
}
pub(crate) fn start<F>(page: String, success: &'static str, submit: F) -> Option<Arc<Session>>
where
    F: Fn(&[u8], &Session) -> Result<Submission, &'static str> + 'static,
{
    cached(page, success, None, submit)
}

pub(crate) fn start_https(
    page: String,
    success: &'static str,
    ready: impl FnOnce(&Session, Option<[u8; 32]>) + 'static,
    submit: impl Fn(&[u8], &Session) -> Result<Submission, &'static str> + 'static,
) -> Option<Arc<Session>> {
    cached(page, success, Some(Box::new(ready)), submit)
}

fn cached(
    page: String,
    success: &'static str,
    ready: Option<CertificateReady>,
    submit: impl Fn(&[u8], &Session) -> Result<Submission, &'static str> + 'static,
) -> Option<Arc<Session>> {
    serve_page(Page::Cached(page), success, ready, move |req, session| {
        let Request::Submit(data) = req else {
            return Err("Use the form on Mosaic.");
        };
        submit(data, session)
    })
}

pub(crate) fn start_live<F>(handle: F) -> Option<Arc<Session>>
where
    F: Fn(Request, &Session) -> Result<Submission, &'static str> + 'static,
{
    serve_page(Page::Live, "", None, handle)
}

fn serve_page<F>(
    page: Page,
    success: &'static str,
    certificate_ready: Option<CertificateReady>,
    submit: F,
) -> Option<Arc<Session>>
where
    F: Fn(Request, &Session) -> Result<Submission, &'static str> + 'static,
{
    let (listener, host) = Socket::bind()?;
    let scheme = if certificate_ready.is_some() {
        "https"
    } else {
        "http"
    };
    let path = unsafe {
        format!(
            "/{:08x}{:08x}{:08x}{:08x}",
            esp_random(),
            esp_random(),
            esp_random(),
            esp_random()
        )
    };
    let session = Arc::new(Session {
        url: format!("{scheme}://{host}{path}"),
        opened: AtomicU32::new(seconds() as u32),
        closed: AtomicBool::new(false),
    });
    let server = Server {
        listener,
        host,
        path,
        session: session.clone(),
        page,
        success,
        certificate_ready,
        submit,
    };
    // The HTTPS worker also signs a P-256 certificate and performs the handshake.
    let stack_bytes = if server.certificate_ready.is_some() {
        32768
    } else {
        16384
    };
    spawn_with_stack(c"mosaic_setup", server, serve::<F>, stack_bytes).then_some(session)
}
pub(crate) fn decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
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
pub(crate) enum Request<'a> {
    Page,
    Readings,
    Submit(&'a [u8]),
}
fn request<'a>(
    data: &'a [u8],
    host: &str,
    path: &str,
    secure: bool,
) -> Result<Option<Request<'a>>, &'static str> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut headers);
    let httparse::Status::Complete(n) = req.parse(data).map_err(|_| "Invalid request.")? else {
        return Ok(None);
    };
    if secure
        && ["Host", "Origin", "Content-Type", "Content-Length"]
            .iter()
            .any(|name| {
                req.headers
                    .iter()
                    .filter(|h| h.name.eq_ignore_ascii_case(name))
                    .nth(1)
                    .is_some()
            })
    {
        return Err("Invalid request.");
    }
    let header = |name: &str| {
        req.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
    };
    if header("Host") != Some(host.as_bytes()) {
        return Err("Open the current address shown on Mosaic.");
    }
    if req.method == Some("GET") && req.path.and_then(|p| p.strip_suffix("?readings")) == Some(path)
    {
        return Ok(Some(Request::Readings));
    }
    if req.path != Some(path) {
        return Err("Open the current address shown on Mosaic.");
    }
    match req.method {
        Some("GET") => Ok(Some(Request::Page)),
        Some("POST") => {
            let origin_ok = match header("Origin") {
                Some(origin) if secure => origin.strip_prefix(b"https://") == Some(host.as_bytes()),
                Some(origin) => origin.strip_prefix(b"http://") == Some(host.as_bytes()),
                None => !secure,
            };
            if header("Transfer-Encoding").is_some()
                || header("Content-Type") != Some(b"application/x-www-form-urlencoded")
                || !origin_ok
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
            Ok(Some(Request::Submit(&data[n..n + size])))
        }
        _ => Err("Use the form on Mosaic."),
    }
}
impl<F: Fn(Request, &Session) -> Result<Submission, &'static str>> Server<F> {
    fn active(&self) -> bool {
        self.session.active()
    }
    fn handle(&mut self, socket: Socket) {
        let mut buf = Zeroizing::new(vec![0; 6144]);
        let mut used = 0;
        let deadline = seconds() + 6;
        while self.active() && seconds() < deadline && used < buf.len() {
            let n = if let Some(tls) = &socket.1 {
                let n = tls.read(&mut buf[used..]);
                if https::retry(&socket, n) {
                    continue;
                }
                n
            } else {
                if !socket.ready(1) {
                    continue;
                }
                unsafe { lwip_recv(socket.0, buf[used..].as_mut_ptr(), buf.len() - used, 8) }
            };
            if n <= 0 {
                break;
            }
            used += n as usize;
            let req = match request(&buf[..used], &self.host, &self.path, socket.1.is_some()) {
                Ok(None) => continue,
                Ok(Some(Request::Page)) => {
                    if let Page::Cached(page) = &self.page {
                        socket.form("200 OK", page, None);
                        break;
                    }
                    Request::Page
                }
                Ok(Some(Request::Readings)) if matches!(self.page, Page::Cached(_)) => {
                    socket.reply("404 Not Found", "text/plain", "Page unavailable.");
                    break;
                }
                Ok(Some(req)) => req,
                Err(message) => {
                    socket.reply("400 Bad Request", "text/plain", message);
                    break;
                }
            };
            match (self.submit)(req, &self.session) {
                Ok(Submission::Readings(html)) => {
                    socket.send_document("200 OK", "text/html", "", &html, "frame-ancestors 'self'")
                }
                Ok(Submission::Preview(html)) => match &mut self.page {
                    Page::Live => socket.send_document(
                        "200 OK",
                        "text/html",
                        "",
                        &html,
                        "frame-src 'self'; frame-ancestors 'none'",
                    ),
                    Page::Cached(page) => {
                        *page = html;
                        socket.form("200 OK", page, None);
                    }
                },
                Ok(Submission::Redirect(fragment)) => socket.send_body(
                    "303 See Other",
                    "text/plain",
                    &format!("Location: {}{fragment}\r\n", self.path),
                    "",
                ),
                Ok(Submission::Csv { filename, data }) => socket.send_body(
                    "200 OK",
                    "text/csv",
                    &format!("Content-Disposition: attachment; filename={filename}\r\n"),
                    &data,
                ),
                Ok(Submission::Saved) => {
                    self.session.closed.store(true, Ordering::Release);
                    socket.reply("200 OK", "text/plain", self.success);
                }
                Err(message) => match &self.page {
                    Page::Cached(page) if self.active() => {
                        socket.form("422 Unprocessable Content", page, Some(message))
                    }
                    _ => socket.reply("422 Unprocessable Content", "text/plain", message),
                },
            }
            break;
        }
    }
    fn run(&mut self) {
        // Generate the ephemeral certificate on the setup task, off LVGL's stack.
        let identity = if let Some(ready) = self.certificate_ready.take() {
            let id = self
                .host
                .split_once(':')
                .and_then(|(ip, _)| ip.parse().ok())
                .and_then(certificate::Identity::generate);
            ready(
                &self.session,
                id.as_ref().map(certificate::Identity::fingerprint),
            );
            let Some(id) = id else {
                self.session.closed.store(true, Ordering::Release);
                return;
            };
            Some(id)
        } else {
            None
        };
        while self.active() {
            if !self.listener.ready(1) {
                continue;
            }
            let fd = unsafe { lwip_accept(self.listener.0, ptr::null_mut(), ptr::null_mut()) };
            if fd >= 0 {
                let mut socket = Socket(fd, None);
                if let Some(id) = &identity {
                    let Some(tls) = https::Tls::accept(&socket, id, &self.session) else {
                        continue;
                    };
                    socket.1 = Some(tls);
                }
                self.handle(socket);
            }
        }
    }
}
extern "C" fn serve<F: Fn(Request, &Session) -> Result<Submission, &'static str>>(
    arg: *mut c_void,
) {
    let mut server = unsafe { Box::from_raw(arg.cast::<Server<F>>()) };
    server.run();
    drop(server);
    unsafe { vTaskDelete(ptr::null_mut()) }
}

unsafe extern "C" {
    fn lv_qrcode_create(parent: Widget) -> Widget;
    fn lv_qrcode_set_size(obj: Widget, size: i32);
    fn lv_qrcode_set_quiet_zone(obj: Widget, enabled: bool);
}

pub(crate) unsafe fn qr_code(parent: Widget, x: i32, y: i32, size: i32) -> Widget {
    unsafe {
        let qr = lv_qrcode_create(parent);
        lv_qrcode_set_size(qr, size);
        lv_qrcode_set_quiet_zone(qr, true);
        lv_obj_set_pos(qr, x, y);
        qr
    }
}

pub(crate) unsafe fn setup_screen(title: &str) -> (Widget, Widget, Widget, Widget) {
    unsafe {
        let setup_screen = screen();
        let cancel = button(setup_screen, 16, 16, 94, c"Back");
        label(setup_screen, 126, 30, 335, title);
        let qr = qr_code(setup_screen, 128, 85, 224);
        label(
            setup_screen,
            24,
            324,
            432,
            "Scan or open this address on the same Wi-Fi.",
        );
        let address = label(setup_screen, 24, 393, 432, "");
        (setup_screen, cancel, qr, address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_form_requires_the_current_url_and_one_matching_https_origin() {
        let host = "192.168.1.42:50000";
        let path = "/0123456789abcdef0123456789abcdef";
        let origin = format!("Origin: https://{host}\r\n");
        let post = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\n{origin}Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 8\r\n\r\nkey=test"
        );
        assert!(matches!(
            request(post.as_bytes(), host, path, true),
            Ok(Some(Request::Submit(b"key=test")))
        ));
        for wrong in [
            post.replace(&origin, ""),
            post.replace("https://", "http://"),
            post.replace("https://", "https://other."),
            post.replace(&origin, &origin.repeat(2)),
            post.replace(path, "/old-session"),
            post.replace("Host: ", "Host: wrong."),
        ] {
            assert!(request(wrong.as_bytes(), host, path, true).is_err());
        }
    }

    #[test]
    fn readings_use_only_the_active_pairing_address_and_get_method() {
        let host = "192.168.1.42:50000";
        let path = "/0123456789abcdef";
        let get = format!("GET {path}?readings HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert!(matches!(
            request(get.as_bytes(), host, path, false),
            Ok(Some(Request::Readings))
        ));
        assert!(request(get.as_bytes(), host, "/expired", false).is_err());
        assert!(request(get.as_bytes(), "other-host", path, false).is_err());
        assert!(request(get.replace("GET", "POST").as_bytes(), host, path, false).is_err());
    }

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
                request(&post.as_bytes()[..i], host, path, false),
                Ok(None)
            ));
        }
        let Ok(Some(Request::Submit(f))) = request(post.as_bytes(), host, path, false) else {
            panic!()
        };
        assert_eq!(f, body.as_bytes());
        assert!(request(post.as_bytes(), host, "/expired", false).is_err());
        assert!(request(post.as_bytes(), "some-other-host", path, false).is_err());
        let other_origin = post.replace(
            &format!("Origin: http://{host}"),
            "Origin: http://other-host",
        );
        assert!(request(other_origin.as_bytes(), host, path, false).is_err());
    }
}
