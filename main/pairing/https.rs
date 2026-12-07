//! ESP-TLS server adapter for a single accepted socket. The listener never
//! speaks HTTP when a secure session is requested, even on handshake failure.
use super::{Session, Socket, certificate::Identity};
use crate::device::seconds;
use core::ffi::{c_int, c_void};

type Handle = *mut c_void;

// ESP-IDF 6.2 esp_tls_cfg_server_t with the options checked by CMake.
#[repr(C)]
#[derive(Default)]
struct Config {
    alpn: Handle,
    ca: *const u8,
    ca_len: u32,
    cert: *const u8,
    cert_len: u32,
    key: *const u8,
    key_config: Handle,
    key_len: u32,
    password: *const u8,
    password_len: u32,
    ecdsa_peripheral: bool,
    efuse_low: u8,
    efuse_high: u8,
    curve: u32,
    secure_element: bool,
    timeout_ms: u32,
    user_data: Handle,
    version: u32,
    suites: *const c_int,
    groups: *const u16,
}

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<Config>() == 72);
    assert!(core::mem::offset_of!(Config, cert) == 12);
    assert!(core::mem::offset_of!(Config, key_len) == 28);
    assert!(core::mem::offset_of!(Config, suites) == 64);
};

unsafe extern "C" {
    fn lwip_fcntl(fd: c_int, cmd: c_int, value: c_int) -> c_int;
    fn esp_tls_init() -> Handle;
    fn esp_tls_server_session_init(config: *mut Config, fd: c_int, tls: Handle) -> c_int;
    fn esp_tls_server_session_continue_async(tls: Handle) -> c_int;
    fn esp_tls_server_session_delete(tls: Handle);
    fn esp_tls_conn_read(tls: Handle, buf: *mut u8, n: usize) -> isize;
    fn esp_tls_conn_write(tls: Handle, buf: *const u8, n: usize) -> isize;
}

pub(super) struct Tls(Handle);

impl Drop for Tls {
    fn drop(&mut self) {
        // The server API releases the TLS context. Socket still owns the fd.
        unsafe { esp_tls_server_session_delete(self.0) }
    }
}

impl Tls {
    pub fn accept(socket: &Socket, id: &Identity, session: &Session) -> Option<Self> {
        const F_SETFL: i32 = 4;
        const O_NONBLOCK: i32 = 0x4000;
        // TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, AES_256_GCM_SHA384
        static SUITES: [i32; 3] = [0xc02b, 0xc02c, 0];
        let mut cfg = Config {
            cert: id.cert.as_ptr(),
            cert_len: id.cert.len() as u32,
            key: id.key.as_bytes().as_ptr(),
            key_len: id.key.as_bytes().len() as u32,
            version: 1, // ESP_TLS_VER_TLS_1_2
            suites: SUITES.as_ptr(),
            ..Config::default()
        };
        unsafe {
            if lwip_fcntl(socket.0, F_SETFL, O_NONBLOCK) != 0 {
                return None;
            }
            let raw = esp_tls_init();
            if raw.is_null() {
                return None;
            }
            let tls = Self(raw);
            if esp_tls_server_session_init(&mut cfg, socket.0, raw) != 0 {
                return None;
            }
            let deadline = seconds() + 6;
            while session.active() && seconds() < deadline {
                let result = esp_tls_server_session_continue_async(raw);
                if result == 0 {
                    return Some(tls);
                }
                if !retry(socket, result as isize) {
                    return None;
                }
            }
        }
        None
    }
    pub fn read(&self, buf: &mut [u8]) -> isize {
        unsafe { esp_tls_conn_read(self.0, buf.as_mut_ptr(), buf.len()) }
    }
    pub fn write(&self, buf: &[u8]) -> isize {
        unsafe { esp_tls_conn_write(self.0, buf.as_ptr(), buf.len()) }
    }
}

// All callers bound the polling loop by a deadline. Read TLS before polling:
// a complete application record may already be buffered inside mbedTLS.
pub(super) fn retry(socket: &Socket, result: isize) -> bool {
    let events = match result {
        -0x6900 => 1, // MBEDTLS_ERR_SSL_WANT_READ
        -0x6880 => 8, // MBEDTLS_ERR_SSL_WANT_WRITE
        _ => return false,
    };
    socket.ready(events);
    true
}
