use core::{
    ffi::{CStr, c_int, c_void},
    ptr::{self, NonNull},
    slice,
};

pub(super) const SIDE: usize = 480;
pub(super) type Failure = &'static CStr;
const UNAVAILABLE: Failure = c"Camera unavailable.";
const LOST: Failure = c"Camera stopped responding.";
const FORMAT: Failure = c"Unsupported camera frame.";
const CLEANUP: Failure = c"Could not release the camera.";

// mosaico_module_camera.h in the pinned ESP-Mosaico BSP.
#[derive(Default)]
#[repr(C)]
struct Frame {
    data: *const u8,
    size: usize,
    index: u32,
    width: u32,
    height: u32,
    bytes_per_line: u32,
    pixel_format: u32,
}

type Handle = *mut c_void;
unsafe extern "C" {
    fn mosaico_camera_new(defaults: *const c_void, out: *mut Handle) -> c_int;
    fn mosaico_camera_open(camera: Handle) -> c_int;
    fn mosaico_camera_start_stream(camera: Handle) -> c_int;
    fn mosaico_camera_get_frame(camera: Handle, out: *mut Frame) -> c_int;
    fn mosaico_camera_return_frame(camera: Handle, frame: *const Frame) -> c_int;
    fn mosaico_camera_del(camera: Handle) -> c_int;
    fn esp_cache_msync(addr: *mut c_void, size: usize, flags: u32) -> c_int;
    fn heap_caps_aligned_alloc(alignment: usize, size: usize, caps: u32) -> Handle;
    fn heap_caps_free(p: Handle);
}

pub(super) struct Pixels(NonNull<u16>);

impl Pixels {
    pub fn new() -> Result<Self, Failure> {
        // Keep the two LVGL RGB565 buffers in 8-bit-addressable PSRAM.
        let data = unsafe { heap_caps_aligned_alloc(64, SIDE * SIDE * 2, (1 << 10) | (1 << 2)) };
        NonNull::new(data.cast())
            .map(Self)
            .ok_or(c"Not enough memory for the camera.")
    }

    pub fn as_ptr(&self) -> Handle {
        self.0.as_ptr().cast()
    }
}

impl Drop for Pixels {
    fn drop(&mut self) {
        unsafe { heap_caps_free(self.as_ptr()) }
    }
}

pub(super) struct Camera {
    handle: Handle,
    borrowed: Option<Frame>,
}

impl Camera {
    pub fn new() -> Self {
        Self {
            handle: ptr::null_mut(),
            borrowed: None,
        }
    }

    pub fn start(&mut self) -> Result<(), Failure> {
        self.close()?; // Retry any driver cleanup that failed on the previous visit.
        unsafe {
            // NULL selects the BSP defaults: require a valid camera EEPROM on H2,
            // then probe the sensor. Never drive the pins of an unidentified module.
            match mosaico_camera_new(ptr::null(), &mut self.handle) {
                0 => {}
                0x105 | 0x107 => return Err(c"No camera detected in the left slot."),
                _ => return Err(UNAVAILABLE),
            }
            if mosaico_camera_open(self.handle) != 0
                || mosaico_camera_start_stream(self.handle) != 0
            {
                return Err(UNAVAILABLE);
            }
        }
        Ok(())
    }

    fn return_frame(&mut self) -> Result<(), Failure> {
        if let Some(frame) = &self.borrowed {
            if unsafe { mosaico_camera_return_frame(self.handle, frame) } != 0 {
                return Err(LOST);
            }
            self.borrowed = None;
        }
        Ok(())
    }

    pub fn close(&mut self) -> Result<(), Failure> {
        self.return_frame()?;
        if !self.handle.is_null() {
            // del stops streaming, frees capture buffers and releases the slot.
            if unsafe { mosaico_camera_del(self.handle) } != 0 {
                return Err(CLEANUP);
            }
            self.handle = ptr::null_mut();
        }
        Ok(())
    }

    pub fn next(&mut self, pixels: &mut Pixels) -> Result<bool, Failure> {
        let mut frame = Frame::default();
        match unsafe { mosaico_camera_get_frame(self.handle, &mut frame) } {
            0 => {}
            0x104 | 0x107 => return Ok(false), // Incomplete frame or dequeue timeout
            _ => return Err(LOST),
        }
        let result = frame.render(pixels);
        self.borrowed = Some(frame);
        self.return_frame()?;
        result.map(|()| true)
    }
}

impl Frame {
    fn render(&self, pixels: &mut Pixels) -> Result<(), Failure> {
        if self.pixel_format != u32::from_le_bytes(*b"UYVY")
            || self.data.is_null()
            || self.size == 0
            || self.size > isize::MAX as usize
        {
            return Err(FORMAT);
        }
        unsafe {
            // DMA wrote this buffer. Invalidate the CPU cache before reading it.
            if esp_cache_msync(self.data.cast_mut().cast(), self.size, (1 << 3) | 1) != 0 {
                return Err(LOST);
            }
            let source = slice::from_raw_parts(self.data, self.size);
            // Mark the destination as uninitialized: the first frame fills every pixel.
            let dest = slice::from_raw_parts_mut(pixels.0.as_ptr().cast(), SIDE * SIDE);
            render::<SIDE>(
                source,
                self.width as usize,
                self.height as usize,
                self.bytes_per_line as usize,
                dest,
            )
        }
    }
}

fn rgb565(y: u8, u: i32, v: i32) -> u16 {
    // BT.601 limited-range Y'CbCr, as supplied by both Mosaico sensor profiles.
    let luma = 298 * (i32::from(y) - 16) + 128;
    let channel = |chroma: i32| ((luma + chroma) >> 8).clamp(0, 255) as u16;
    (channel(409 * v) >> 3) << 11
        | (channel(-100 * u - 208 * v) >> 2) << 5
        | (channel(516 * u) >> 3)
}

fn render<const N: usize>(
    source: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    dest: &mut [core::mem::MaybeUninit<u16>],
) -> Result<(), Failure> {
    let row_bytes = width.checked_mul(2).ok_or(FORMAT)?;
    let stride = if stride == 0 { row_bytes } else { stride };
    if width < 2
        || !width.is_multiple_of(2)
        || height == 0
        || stride < row_bytes
        || source.len() / stride < height
        || dest.len() != N * N
    {
        return Err(FORMAT);
    }
    let crop = width.min(height);
    let left = (width - crop) / 2;
    let top = (height - crop) / 2;
    let offsets: [usize; N] = core::array::from_fn(|i| i * crop / N);
    // Center crop and rotate the sensor image counterclockwise to board orientation.
    // Work in bands so transposing the image keeps recently written pixels in cache.
    for band in (0..N).step_by(16) {
        for (x, &offset) in offsets.iter().enumerate() {
            let row = &source[(top + offset) * stride..][..row_bytes];
            for y in band..(band + 16).min(N) {
                let sx = left + offsets[N - 1 - y];
                let pair = (sx & !1) * 2;
                let luma = row[pair + 1 + 2 * (sx & 1)];
                let u = i32::from(row[pair]) - 128;
                let v = i32::from(row[pair + 2]) - 128;
                dest[y * N + x].write(rgb565(luma, u, v));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::MaybeUninit;

    #[test]
    fn centered_rotated_uyvy_preview_honors_stride_and_pair_order() {
        let source = [
            128, 38, 128, 16, 128, 235, 128, 42, 0, 0, 128, 45, 128, 235, 128, 16, 128, 50, 0, 0,
        ];
        let mut result = [MaybeUninit::uninit(); 4];
        render::<2>(&source, 4, 2, 10, &mut result).unwrap();
        assert_eq!(
            result.map(|p| unsafe { p.assume_init() }),
            [0xffff, 0, 0, 0xffff]
        );
        assert_eq!(rgb565(81, -38, 112), 0xf800);
        assert!(render::<2>(&source[..15], 4, 2, 10, &mut result).is_err());
        assert!(render::<2>(&source, 3, 2, 8, &mut result).is_err());
    }
}
