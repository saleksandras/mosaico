use core::ffi::{CStr, c_char, c_int, c_void};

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
}

pub(crate) struct Tls(Handle);
impl Drop for Tls {
    fn drop(&mut self) {
        unsafe {
            esp_transport_destroy(self.0);
        }
    }
}

impl Tls {
    pub fn connect(host: &CStr) -> Option<Self> {
        let handle = unsafe { esp_transport_ssl_init() };
        if handle.is_null() {
            return None;
        }
        let tls = Self(handle);
        unsafe {
            esp_transport_ssl_crt_bundle_attach(tls.0, esp_crt_bundle_attach);
            (esp_transport_connect(tls.0, host.as_ptr(), 443, 8000) == 0).then_some(tls)
        }
    }

    pub fn write(&mut self, bytes: &[u8], timeout_ms: i32) -> i32 {
        unsafe { esp_transport_write(self.0, bytes.as_ptr(), bytes.len() as i32, timeout_ms) }
    }

    pub fn read(&mut self, buffer: &mut [u8], timeout_ms: i32) -> i32 {
        unsafe { esp_transport_read(self.0, buffer.as_mut_ptr(), buffer.len() as i32, timeout_ms) }
    }
}
