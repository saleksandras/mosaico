// RGB565 input and output match the camera canvas. The pinned esp_new_jpeg
// component supplies the ESP32-S31 codec used by the board's camera example.
use crate::camera::{Failure, Pixels, SIDE};
use alloc::vec::Vec;
use core::{ffi::c_void, ptr};

pub(super) const MAX_BYTES: usize = 256 * 1024;
const RGB565_LE: u32 = u32::from_le_bytes(*b"RGBL");
const PIXEL_BYTES: i32 = (SIDE * SIDE * 2) as i32;
type Handle = *mut c_void;

#[repr(C)]
struct EncoderConfig {
    width: i32,
    height: i32,
    format: u32,
    subsampling: u32,
    quality: u8,
    rotation: u32,
    task: bool,
    priority: u8,
    core: u8,
}

#[repr(C)]
#[derive(Default)]
struct DecoderConfig {
    format: u32,
    scale: [u16; 2],
    clip: [u16; 2],
    rotation: u32,
    block_mode: bool,
}

#[repr(C)]
struct DecoderIo {
    input: *mut u8,
    size: i32,
    remaining: i32,
    output: *mut u8,
    output_size: i32,
}

unsafe extern "C" {
    fn jpeg_enc_open(config: *mut EncoderConfig, out: *mut Handle) -> i32;
    fn jpeg_enc_process(
        handle: Handle,
        pixels: *const u8,
        bytes: i32,
        out: *mut u8,
        capacity: i32,
        written: *mut i32,
    ) -> i32;
    fn jpeg_enc_close(handle: Handle) -> i32;
    fn jpeg_dec_open(config: *mut DecoderConfig, out: *mut Handle) -> i32;
    fn jpeg_dec_parse_header(handle: Handle, io: *mut DecoderIo, size: *mut [u16; 2]) -> i32;
    fn jpeg_dec_get_outbuf_len(handle: Handle, len: *mut i32) -> i32;
    fn jpeg_dec_process(handle: Handle, io: *mut DecoderIo) -> i32;
    fn jpeg_dec_close(handle: Handle) -> i32;
}

pub(super) fn buffer() -> Result<Vec<u8>, Failure> {
    let mut data = Vec::new();
    data.try_reserve_exact(MAX_BYTES)
        .map_err(|_| c"Not enough photo memory.")?;
    data.resize(MAX_BYTES, 0);
    Ok(data)
}

pub(super) fn encode(pixels: &Pixels) -> Result<Vec<u8>, Failure> {
    let mut data = buffer()?;
    let mut config = EncoderConfig {
        width: SIDE as i32,
        height: SIDE as i32,
        format: RGB565_LE,
        subsampling: 3, // 4:2:0
        quality: 80,
        rotation: 0,
        task: false,
        priority: 0,
        core: 0,
    };
    let mut handle = ptr::null_mut();
    let mut written = 0;
    unsafe {
        if jpeg_enc_open(&mut config, &mut handle) != 0 {
            return Err(c"Could not start JPEG encoder.");
        }
        let result = jpeg_enc_process(
            handle,
            pixels.as_ptr().cast(),
            PIXEL_BYTES,
            data.as_mut_ptr(),
            data.len() as i32,
            &mut written,
        );
        jpeg_enc_close(handle);
        if result != 0 || !(1..=MAX_BYTES as i32).contains(&written) {
            return Err(c"Could not encode photo.");
        }
    }
    data.truncate(written as usize);
    Ok(data)
}

pub(super) fn decode(data: &mut [u8]) -> Result<Pixels, Failure> {
    let pixels = Pixels::new()?;
    let mut config = DecoderConfig {
        format: RGB565_LE,
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    let mut dimensions = [0; 2];
    let mut bytes = 0;
    let mut io = DecoderIo {
        input: data.as_mut_ptr(),
        size: data.len() as i32,
        remaining: 0,
        output: pixels.as_ptr().cast(),
        output_size: 0,
    };
    unsafe {
        if jpeg_dec_open(&mut config, &mut handle) != 0 {
            return Err(c"Could not start JPEG decoder.");
        }
        let ok = jpeg_dec_parse_header(handle, &mut io, &mut dimensions) == 0
            && dimensions == [SIDE as u16; 2]
            && jpeg_dec_get_outbuf_len(handle, &mut bytes) == 0
            && bytes == PIXEL_BYTES
            && jpeg_dec_process(handle, &mut io) == 0;
        jpeg_dec_close(handle);
        if !ok {
            return Err(c"Could not display this photo.");
        }
    }
    Ok(pixels)
}
