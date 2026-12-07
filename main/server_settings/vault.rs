//! The OpenAI key has its own encrypted partition. The normal Wi-Fi NVS
//! initializer must never see this partition or provision an eFuse on boot.
use super::{
    API_KEY, MAX_KEY, NAMESPACE, nvs_close, nvs_commit, nvs_erase_key, nvs_get_str, nvs_set_str,
    valid_key,
};
use alloc::{vec, vec::Vec};
use core::{
    ffi::{CStr, c_char, c_int, c_void},
    ops::Deref,
    ptr,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};
use zeroize::Zeroizing;

mod probe;
use probe::Area;

const SPARE: &CStr = c"voice_spare";
const PARTITION: &CStr = c"voice_keys";
const LEGACY: &CStr = c"nvs";
const NOT_FOUND: i32 = 0x1102;
const NOT_INITIALIZED: i32 = 0x1101;
const READWRITE_PURGE: i32 = 2;
// Pinned ESP32-S31 esp_efuse_chip.h. The HMAC peripheral takes an index,
// esp_efuse_* takes a physical block number (KEY0 starts at block 4).
const KEY0_BLOCK: u32 = 4;
const LAST_SLOT: u8 = 4; // KEY0 through KEY4. Block 9 is system data on S31.
const SLOT_KEY: &CStr = c"vault_slot";
const UNMOUNTED: u8 = u8::MAX;
const HMAC_UP: u32 = 8;
static MOUNTED: AtomicU8 = AtomicU8::new(UNMOUNTED);
static READY: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn esp_partition_find_first(kind: u32, subtype: u32, label: *const c_char) -> *const c_void;
    fn esp_partition_read(part: *const c_void, offset: usize, data: *mut u8, len: usize) -> c_int;
    static ESP_EFUSE_WR_DIS_RD_DIS: [*const c_void; 2];
    fn esp_efuse_read_field_bit(field: *const *const c_void) -> bool;
    fn esp_efuse_key_block_unused(block: u32) -> bool;
    fn esp_efuse_get_key_purpose(block: u32) -> u32;
    fn esp_efuse_get_key_dis_read(block: u32) -> bool;
    fn esp_efuse_get_key_dis_write(block: u32) -> bool;
    fn esp_efuse_get_keypurpose_dis_write(block: u32) -> bool;
    fn esp_efuse_write_key(block: u32, purpose: u32, key: *const u8, size: usize) -> c_int;
    fn esp_fill_random(buffer: *mut u8, len: usize);
    fn wifi_station_is_connected() -> bool;
    fn nvs_sec_provider_register_hmac(id: *const u32, scheme: *mut *mut c_void) -> c_int;
    fn nvs_flash_read_security_cfg_v2(scheme: *mut c_void, keys: *mut u8) -> c_int;
    fn nvs_sec_provider_deregister(scheme: *mut c_void) -> c_int;
    fn nvs_flash_secure_init_partition(part: *const c_char, keys: *mut u8) -> c_int;
    fn nvs_get_stats(part: *const c_char, stats: *mut [usize; 5]) -> c_int;
    fn nvs_get_u8(handle: u32, name: *const c_char, out: *mut u8) -> c_int;
    fn nvs_set_u8(handle: u32, name: *const c_char, value: u8) -> c_int;
    fn nvs_open_from_partition(
        part: *const c_char,
        ns: *const c_char,
        mode: c_int,
        handle: *mut u32,
    ) -> c_int;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum State {
    Blank(Binding),
    Ready,
    Error(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Unused,
    ProtectedHmac,
    Unavailable,
}

// Keep the old 0..4 identifiers valid. Record location and slot together
// in a single NVS byte so power loss cannot split the two settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) id: u8,
    pub(super) spare: bool,
}

impl Binding {
    fn encoded(self) -> u8 {
        self.id | if self.spare { 0x80 } else { 0 }
    }

    fn decode(raw: u8) -> Option<Self> {
        let id = raw & 0x7f;
        (id <= LAST_SLOT).then_some(Self {
            id,
            spare: raw & 0x80 != 0,
        })
    }

    fn partition(self) -> &'static CStr {
        if self.spare { SPARE } else { PARTITION }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Selection {
    Existing(Binding),
    New(Binding),
}

fn inspect(id: u8) -> Slot {
    let block = KEY0_BLOCK + u32::from(id);
    unsafe {
        if esp_efuse_key_block_unused(block) {
            Slot::Unused
        } else if esp_efuse_get_key_purpose(block) == HMAC_UP
            && esp_efuse_get_key_dis_read(block)
            && esp_efuse_get_key_dis_write(block)
            && esp_efuse_get_keypurpose_dis_write(block)
        {
            Slot::ProtectedHmac
        } else {
            Slot::Unavailable
        }
    }
}

fn select(
    saved: Option<Binding>,
    areas: [Area; 2],
    slot: impl Fn(u8) -> Slot,
) -> Result<Selection, &'static str> {
    if let Some(binding) = saved {
        let area = areas[binding.spare as usize];
        if area == Area::Missing {
            return Err("Flash updated partition table");
        }
        return match slot(binding.id) {
            Slot::Unavailable => Err("Saved eFuse slot unavailable"),
            Slot::Unused if area == Area::Empty => Ok(Selection::New(binding)),
            Slot::ProtectedHmac
                if area == Area::Matched(binding.id)
                    || matches!(area, Area::Empty | Area::Initialized) =>
            {
                Ok(Selection::Existing(binding))
            }
            _ => Err("Saved key cannot open storage"),
        };
    }

    // Older firmware had no slot record. Only trust a key that actually
    // decrypts a live Mosaic namespace in that partition.
    let mut found = None;
    for (index, area) in areas.iter().enumerate() {
        if let Area::Matched(id) = *area {
            if found.is_some() {
                return Err("Two vaults need review");
            }
            found = Some(Binding {
                id,
                spare: index == 1,
            });
        }
    }
    if let Some(binding) = found {
        return Ok(Selection::Existing(binding));
    }
    if areas[0] == Area::Missing || (areas[0] != Area::Empty && areas[1] == Area::Missing) {
        return Err("Flash updated partition table");
    }
    let index = areas
        .iter()
        .position(|a| *a == Area::Empty)
        .ok_or("No empty key storage")?;
    let id = (0..=LAST_SLOT)
        .rev()
        .find(|&id| slot(id) == Slot::Unused)
        .ok_or("No free eFuse key slots")?;
    Ok(Selection::New(Binding {
        id,
        spare: index == 1,
    }))
}

// Save only the non-secret location before the irreversible step.
fn saved_slot() -> Result<Option<Binding>, &'static str> {
    let handle = match Handle::open(LEGACY, 0) {
        Ok(h) => h,
        Err(NOT_FOUND) => return Ok(None),
        Err(_) => return Err("Cannot read key settings"),
    };
    let mut id = 0;
    match unsafe { nvs_get_u8(handle.0, SLOT_KEY.as_ptr(), &mut id) } {
        0 => Binding::decode(id)
            .map(Some)
            .ok_or("Invalid saved eFuse slot"),
        NOT_FOUND => Ok(None),
        _ => Err("Cannot read saved eFuse slot"),
    }
}

fn reserve(binding: Binding) -> bool {
    let Ok(h) = Handle::open(LEGACY, READWRITE_PURGE) else {
        return false;
    };
    if unsafe { nvs_set_u8(h.0, SLOT_KEY.as_ptr(), binding.encoded()) != 0 || nvs_commit(h.0) != 0 }
    {
        return false;
    }
    drop(h);
    saved_slot() == Ok(Some(binding))
}

fn preflight() -> Result<Selection, &'static str> {
    let saved = saved_slot()?;
    let mut areas = [Area::Missing; 2];
    for (index, name) in [PARTITION, SPARE].into_iter().enumerate() {
        if saved.is_some_and(|b| b.spare != (index == 1)) {
            continue;
        }
        areas[index] = probe::area(name, saved.map(|b| b.id))?;
    }
    let selection = select(saved, areas, inspect)?;
    if let Selection::New(binding) = selection {
        if unsafe { esp_efuse_read_field_bit(ptr::addr_of!(ESP_EFUSE_WR_DIS_RD_DIS).cast()) } {
            return Err("eFuse read protection locked");
        }
        if unsafe { nvs_get_stats(binding.partition().as_ptr(), &mut [0; 5]) } != NOT_INITIALIZED {
            return Err("Key partition already in use");
        }
    }
    Ok(selection)
}

// Only the local confirmation button can reach this operation. Wi-Fi must
// be running as the entropy source for esp_fill_random.
pub(super) fn provision(binding: Binding) -> State {
    let id = binding.id;
    if !unsafe { wifi_station_is_connected() } {
        return State::Error("Reconnect to Wi-Fi");
    }
    // Never substitute another slot after the user has reviewed this one.
    if preflight() != Ok(Selection::New(binding)) {
        return State::Error("Review eFuse selection again");
    }
    if !reserve(binding) {
        return State::Error("Cannot save eFuse selection");
    }
    let mut secret = Zeroizing::new([0u32; 8]);
    let len = core::mem::size_of_val(&*secret);
    unsafe { esp_fill_random(secret.as_mut_ptr().cast(), len) };
    let block = KEY0_BLOCK + u32::from(id);
    if secret.iter().all(|&b| b == 0)
        || unsafe { esp_efuse_write_key(block, HMAC_UP, secret.as_ptr().cast(), len) } != 0
        || inspect(id) != Slot::ProtectedHmac
    {
        return State::Error("Could not protect eFuse key");
    }
    prepare()
}

fn derive_keys(id: u8) -> Result<Zeroizing<[u32; 16]>, &'static str> {
    let hmac_id = u32::from(id);
    let mut scheme = ptr::null_mut();
    let mut keys = Zeroizing::new([0u32; 16]);
    unsafe {
        if nvs_sec_provider_register_hmac(&hmac_id, &mut scheme) != 0 {
            return Err("Cannot start hardware HMAC");
        }
        // Only the read API is safe here. The generate API can burn eFuses.
        let status = nvs_flash_read_security_cfg_v2(scheme, keys.as_mut_ptr().cast());
        if nvs_sec_provider_deregister(scheme) != 0 || status != 0 {
            return Err("Cannot derive storage keys");
        }
    }
    Ok(keys)
}

fn mounted_partition() -> Result<&'static CStr, ()> {
    Binding::decode(MOUNTED.load(Ordering::Acquire))
        .map(Binding::partition)
        .ok_or(())
}

fn mount(binding: Binding) -> Result<(), &'static str> {
    let partition = binding.partition().as_ptr();
    let mut keys = derive_keys(binding.id)?;
    unsafe {
        // secure_init_partition also reports success for a plaintext mount.
        if nvs_get_stats(partition, &mut [0; 5]) != NOT_INITIALIZED
            || nvs_flash_secure_init_partition(partition, keys.as_mut_ptr().cast()) != 0
        {
            return Err("Encrypted storage unavailable");
        }
    }
    MOUNTED.store(binding.encoded(), Ordering::Release);
    Ok(())
}

// Called under the display lock. Voice workers only read after migration.
pub(super) fn prepare() -> State {
    if READY.load(Ordering::Acquire) {
        return State::Ready;
    }
    if mounted_partition().is_err() {
        let binding = match preflight() {
            Ok(Selection::Existing(b)) => b,
            Ok(Selection::New(b)) => return State::Blank(b),
            Err(reason) => return State::Error(reason),
        };
        if let Err(reason) = mount(binding) {
            return State::Error(reason);
        }
    }
    if migrate().is_err() {
        return State::Error("Key migration failed");
    }
    READY.store(true, Ordering::Release);
    State::Ready
}

pub(crate) struct Secret(Zeroizing<Vec<u8>>);
impl Deref for Secret {
    type Target = CStr;
    fn deref(&self) -> &CStr {
        CStr::from_bytes_with_nul(&self.0).unwrap()
    }
}
impl Secret {
    pub(super) fn parse(value: &str) -> Option<Self> {
        if value.is_empty()
            || value.len() > MAX_KEY
            || !value.as_bytes().iter().all(u8::is_ascii_graphic)
        {
            return None;
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(value.len() + 1));
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
        Some(Self(bytes))
    }
}

struct Handle(u32);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { nvs_close(self.0) }
    }
}
impl Handle {
    fn open(part: &CStr, mode: i32) -> Result<Self, i32> {
        let mut h = 0;
        let status =
            unsafe { nvs_open_from_partition(part.as_ptr(), NAMESPACE.as_ptr(), mode, &mut h) };
        if status == 0 {
            Ok(Self(h))
        } else {
            Err(status)
        }
    }
}

fn read(part: &CStr) -> Result<Option<Secret>, ()> {
    let handle = match Handle::open(part, 0) {
        Ok(h) => h,
        Err(NOT_FOUND) => return Ok(None),
        Err(_) => return Err(()),
    };
    let mut len = MAX_KEY + 1;
    let mut bytes = Zeroizing::new(vec![0; len]);
    match unsafe {
        nvs_get_str(
            handle.0,
            API_KEY.as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
        )
    } {
        NOT_FOUND => return Ok(None),
        0 if len <= bytes.len() => (),
        _ => return Err(()),
    }
    bytes.truncate(len);
    let key = CStr::from_bytes_with_nul(&bytes).map_err(|_| ())?;
    if !valid_key(key) {
        return Err(());
    }
    Ok(Some(Secret(bytes)))
}

fn write(key: &CStr) -> Result<(), ()> {
    let partition = mounted_partition()?;
    if !valid_key(key) {
        return Err(());
    }
    let h = Handle::open(partition, READWRITE_PURGE).map_err(|_| ())?;
    unsafe {
        if nvs_set_str(h.0, API_KEY.as_ptr(), key.as_ptr()) != 0 || nvs_commit(h.0) != 0 {
            return Err(());
        }
    }
    drop(h);
    (read(partition)?.as_deref() == Some(key))
        .then_some(())
        .ok_or(())
}

fn erase(part: &CStr) -> Result<(), ()> {
    let h = Handle::open(part, READWRITE_PURGE).map_err(|_| ())?;
    unsafe {
        if nvs_erase_key(h.0, API_KEY.as_ptr()) != 0 || nvs_commit(h.0) != 0 {
            return Err(());
        }
    }
    Ok(())
}

fn migrate() -> Result<(), ()> {
    let Some(old) = read(LEGACY)? else {
        return Ok(());
    };
    // A reboot between commit and purge must never overwrite an encrypted key.
    match read(mounted_partition()?)? {
        None => write(&old)?,
        Some(saved) if *saved == *old => (),
        Some(_) => return Err(()),
    }
    erase(LEGACY)
}

pub(crate) fn load() -> Option<Secret> {
    if !READY.load(Ordering::Acquire) {
        return None;
    }
    read(mounted_partition().ok()?).ok().flatten()
}

pub(super) fn save(key: &CStr) -> bool {
    READY.load(Ordering::Acquire) && write(key).is_ok()
}

pub(super) fn remove() -> bool {
    READY.load(Ordering::Acquire) && mounted_partition().and_then(erase).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, ffi::CString};

    #[test]
    fn occupied_flash_uses_only_a_completely_blank_spare() {
        use Area::*;
        let slots = |id| {
            if id == 4 {
                Slot::Unavailable
            } else {
                Slot::Unused
            }
        };
        let fallback = Binding { id: 3, spare: true };
        assert_eq!(
            select(None, [Occupied, Empty], slots),
            Ok(Selection::New(fallback))
        );
        assert_eq!(
            select(None, [Empty, Empty], slots),
            Ok(Selection::New(Binding {
                id: 3,
                spare: false
            }))
        );
        assert!(select(None, [Occupied, Occupied], slots).is_err());
        assert!(select(None, [Occupied, Missing], slots).is_err());
        assert!(select(None, [Empty, Empty], |_| Slot::Unavailable).is_err());
        assert!(select(Some(fallback), [Empty, Occupied], slots).is_err());
        assert_eq!(
            select(Some(fallback), [Occupied, Empty], slots),
            Ok(Selection::New(fallback))
        );
    }

    #[test]
    fn recovery_requires_a_verified_namespace_and_keeps_the_recorded_location() {
        use Area::*;
        for id in 0..=LAST_SLOT {
            for spare in [false, true] {
                let b = Binding { id, spare };
                let mut areas = [Empty; 2];
                areas[spare as usize] = Matched(id);
                assert_eq!(Binding::decode(b.encoded()), Some(b));
                assert_eq!(
                    select(None, areas, |_| Slot::ProtectedHmac),
                    Ok(Selection::Existing(b))
                );
                assert_eq!(
                    select(Some(b), areas, |_| Slot::ProtectedHmac),
                    Ok(Selection::Existing(b))
                );
                assert!(select(Some(b), areas, |_| Slot::Unavailable).is_err());
            }
        }
        assert_eq!(
            Binding::decode(4),
            Some(Binding {
                id: 4,
                spare: false
            })
        );
        for bad in [5, 0x40, 0x85, UNMOUNTED] {
            assert_eq!(Binding::decode(bad), None);
        }
        assert!(select(None, [Matched(4), Matched(2)], |_| Slot::ProtectedHmac).is_err());
        assert!(
            select(Binding::decode(3), [Matched(4), Empty], |_| {
                Slot::ProtectedHmac
            })
            .is_err()
        );
        assert!(select(Binding::decode(0x82), [Empty, Missing], |_| Slot::Unused).is_err());
    }

    // Exercise the real migration, including commit and readback, without an
    // eFuse emulator. Handle 0 is legacy NVS, handle 1 is the protected store.
    #[derive(Default)]
    struct Store {
        keys: [Option<CString>; 2],
        fail_readback: bool,
        committed: bool,
    }
    thread_local! { static STORE: RefCell<Store> = RefCell::default(); }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn nvs_open_from_partition(
        part: *const c_char,
        _: *const c_char,
        mode: i32,
        out: *mut u32,
    ) -> i32 {
        let id = match unsafe { CStr::from_ptr(part) } {
            p if p == LEGACY => 0,
            p if p == PARTITION => 1,
            _ => return -1,
        };
        if mode != 0 && mode != READWRITE_PURGE {
            return -1;
        }
        unsafe { *out = id };
        0
    }

    #[unsafe(no_mangle)]
    extern "C" fn nvs_close(_: u32) {}

    #[unsafe(no_mangle)]
    extern "C" fn nvs_commit(h: u32) -> i32 {
        if h == 1 {
            STORE.with_borrow_mut(|s| s.committed = true);
        }
        0
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn nvs_get_str(
        h: u32,
        _: *const c_char,
        buf: *mut c_char,
        size: *mut usize,
    ) -> i32 {
        STORE.with_borrow(|s| {
            let Some(key) = &s.keys[h as usize] else {
                return NOT_FOUND;
            };
            let len = key.as_bytes_with_nul().len();
            if (h == 1 && s.fail_readback) || len > unsafe { *size } {
                return -1;
            }
            unsafe {
                buf.copy_from_nonoverlapping(key.as_ptr(), len);
                *size = len;
            }
            0
        })
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn nvs_set_str(h: u32, _: *const c_char, value: *const c_char) -> i32 {
        if h != 1 {
            return -1;
        }
        STORE.with_borrow_mut(|s| {
            s.keys[1] = Some(unsafe { CStr::from_ptr(value) }.into());
            s.committed = false;
        });
        0
    }

    #[unsafe(no_mangle)]
    extern "C" fn nvs_erase_key(h: u32, _: *const c_char) -> i32 {
        STORE.with_borrow_mut(|s| {
            if h != 0 || !s.committed || s.keys[0] != s.keys[1] {
                return -1;
            }
            s.keys[0] = None;
            0
        })
    }

    #[test]
    fn migration_requires_verified_storage_and_recovers_after_interruption() {
        let old = Some(CString::from(c"sk-old"));
        STORE.with_borrow_mut(|s| {
            s.keys[0] = old.clone();
            s.fail_readback = true;
        });
        assert!(migrate().is_err()); // No encrypted mount yet.
        MOUNTED.store(3, Ordering::Release);
        assert!(migrate().is_err()); // Readback failed after commit.
        assert!(load().is_none());
        STORE.with_borrow_mut(|s| {
            assert_eq!(s.keys, [old.clone(), old.clone()]);
            assert!(s.committed);
            s.fail_readback = false;
        });
        assert_eq!(migrate(), Ok(()));
        assert_eq!(migrate(), Ok(())); // Reboot after a successful purge.
        STORE.with_borrow_mut(|s| {
            assert_eq!(s.keys, [None, old.clone()]);
            s.keys[0] = Some(CString::from(c"sk-different"));
        });
        assert!(migrate().is_err());
        STORE.with_borrow(|s| assert_eq!(s.keys, [Some(CString::from(c"sk-different")), old]));
        MOUNTED.store(UNMOUNTED, Ordering::Release);
    }
}
