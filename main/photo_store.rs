use crate::{
    camera::{Failure, Pixels},
    photo_jpeg,
};
use alloc::{ffi::CString, format, vec::Vec};
use core::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

const DIRECTORY: &CStr = c"/nand/mosaic-photos";
const TEMP: &CStr = c"/nand/mosaic-photos/capture.tmp";
const SPACE: Failure = c"Photo storage is full.";
const IO: Failure = c"Could not access photo storage.";
// ESP-IDF libc errno and open flags.
const EEXIST: c_int = 17;
const ENOSPC: c_int = 28;
const CREATE_OR_TRUNCATE: c_int = 1 | 0x40 | 0x200; // O_WRONLY | O_CREAT | O_TRUNC
type Handle = *mut c_void;

// ESP-IDF's dirent.h (ESP32-S31).
#[repr(C)]
struct Dirent {
    inode: u16,
    kind: u8,
    name: [u8; 256],
}
unsafe extern "C" {
    fn mosaico_nand_storage_mount(config: *const c_void) -> c_int;
    fn mosaico_nand_storage_unmount() -> c_int;
    fn mosaico_nand_storage_format(config: *const c_void) -> c_int;
    fn mosaico_nand_storage_recoverability() -> c_int;
    fn mosaico_nand_storage_clear_error();
    fn mosaico_nand_storage_reclaim() -> c_int;
    fn mkdir(path: *const c_char, mode: u32) -> c_int;
    fn opendir(path: *const c_char) -> Handle;
    fn readdir(dir: Handle) -> *const Dirent;
    fn closedir(dir: Handle) -> c_int;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn write(fd: c_int, buf: *const u8, len: usize) -> isize;
    fn read(fd: c_int, buf: *mut u8, len: usize) -> isize;
    fn fsync(fd: c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn rename(old: *const c_char, new: *const c_char) -> c_int;
    fn unlink(path: *const c_char) -> c_int;
    fn __errno() -> *mut c_int;
}

fn io_error() -> Failure {
    if unsafe { *__errno() } == ENOSPC {
        SPACE
    } else {
        IO
    }
}

pub(super) enum Error {
    NeedsFormat,
    Message(Failure),
}
impl From<Failure> for Error {
    fn from(message: Failure) -> Self {
        Self::Message(message)
    }
}

fn photo_id(name: &[u8]) -> Option<u32> {
    let digits = name.strip_suffix(b".jpg")?;
    if digits.len() != 8 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    core::str::from_utf8(digits)
        .ok()?
        .parse()
        .ok()
        .filter(|id| *id > 0)
}

fn path(id: u32) -> CString {
    CString::new(format!("/nand/mosaic-photos/{id:08}.jpg")).unwrap()
}

fn scan() -> Result<Vec<u32>, Failure> {
    unsafe {
        if mkdir(DIRECTORY.as_ptr(), 0o755) != 0 && *__errno() != EEXIST {
            return Err(io_error());
        }
        let dir = opendir(DIRECTORY.as_ptr());
        if dir.is_null() {
            return Err(IO);
        }
        let mut ids = Vec::new();
        let result = loop {
            *__errno() = 0;
            let entry = readdir(dir);
            if entry.is_null() {
                break if *__errno() == 0 { Ok(()) } else { Err(IO) };
            }
            let entry = &*entry;
            if entry.kind == 1
                && let Ok(name) = CStr::from_bytes_until_nul(&entry.name)
                && let Some(id) = photo_id(name.to_bytes())
            {
                ids.push(id);
            }
        };
        if closedir(dir) != 0 {
            return Err(IO);
        }
        result?;
        ids.sort_unstable();
        Ok(ids)
    }
}

// One worker owns the directory and serializes captures, browsing and setup.
#[derive(Default)]
pub(super) struct Store {
    ids: Option<Vec<u32>>,
}

impl Store {
    pub fn ids(&mut self) -> Result<&[u32], Error> {
        unsafe { mosaico_nand_storage_clear_error() };
        // The index survives a return to the preview. The filesystem mount
        // does not. The BSP makes mounting an already-open volume a no-op.
        if unsafe { mosaico_nand_storage_mount(ptr::null()) } != 0 {
            return Err(if unsafe { mosaico_nand_storage_recoverability() } == 1 {
                Error::NeedsFormat
            } else {
                Error::Message(IO)
            });
        }
        if self.ids.is_none() {
            self.ids = Some(scan()?);
        }
        Ok(self.ids.as_deref().unwrap())
    }

    pub fn unmount(&self) -> Result<(), Failure> {
        if unsafe { mosaico_nand_storage_unmount() } != 0 {
            return Err(c"Could not release photo storage.");
        }
        Ok(())
    }

    pub fn format(&mut self) -> Result<(), Failure> {
        self.ids = None;
        if unsafe { mosaico_nand_storage_format(ptr::null()) } != 0 {
            return Err(c"Could not prepare photo storage.");
        }
        Ok(())
    }

    pub fn save(&mut self, frame: &Pixels) -> Result<u32, Error> {
        let id = self.ids()?.last().copied().unwrap_or(0) + 1;
        if id > 99_999_999 {
            return Err(SPACE.into());
        }
        let jpeg = photo_jpeg::encode(frame)?;
        let dest = path(id);
        // A reset before the rename leaves only a temporary file. The next
        // capture truncates it, and directory scans ignore it.
        unsafe {
            let fd = open(TEMP.as_ptr(), CREATE_OR_TRUNCATE, 0o600_u32);
            if fd < 0 {
                return Err(io_error().into());
            }
            let result = write_all(fd, &jpeg);
            let closed = close(fd);
            let result = result.and_then(|()| {
                if closed == 0 && rename(TEMP.as_ptr(), dest.as_ptr()) == 0 {
                    Ok(())
                } else {
                    Err(io_error())
                }
            });
            if let Err(error) = result {
                unlink(TEMP.as_ptr());
                self.ids = None; // Re-scan the committed directory before retrying.
                return Err(error.into());
            }
        }
        self.ids.as_mut().unwrap().push(id);
        Ok(id)
    }

    pub fn reclaim(&self) {
        // Maintenance is best effort after a committed save. A cold sweep may
        // take seconds and always runs outside the display lock.
        unsafe {
            mosaico_nand_storage_reclaim();
        }
    }

    pub fn load(&self, id: u32) -> Result<Pixels, Failure> {
        let mut data = photo_jpeg::buffer()?;
        let fd = unsafe { open(path(id).as_ptr(), 0) };
        if fd < 0 {
            return Err(IO);
        }
        let mut size = 0;
        let result = loop {
            if size == data.len() {
                let mut extra = 0;
                break if unsafe { read(fd, &mut extra, 1) } == 0 {
                    Ok(())
                } else {
                    Err(IO)
                };
            }
            let tail = &mut data[size..];
            let n = unsafe { read(fd, tail.as_mut_ptr(), tail.len()) };
            if n < 0 {
                break Err(IO);
            }
            if n == 0 {
                break Ok(());
            }
            size += n as usize;
        };
        unsafe {
            close(fd);
        }
        result?;
        photo_jpeg::decode(&mut data[..size])
    }
}

fn write_all(fd: c_int, mut bytes: &[u8]) -> Result<(), Failure> {
    while !bytes.is_empty() {
        let n = unsafe { write(fd, bytes.as_ptr(), bytes.len()) };
        if n <= 0 {
            return Err(io_error());
        }
        bytes = &bytes[n as usize..];
    }
    if unsafe { fsync(fd) } != 0 {
        return Err(io_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gallery_only_indexes_committed_mosaic_photos() {
        assert_eq!(photo_id(b"00000015.jpg"), Some(15));
        for name in [
            b"capture.tmp".as_slice(),
            b"00000000.jpg",
            b"00000001.jpg.tmp",
            b"+0000001.jpg",
            b"42.jpg",
        ] {
            assert_eq!(photo_id(name), None);
        }
    }
}
