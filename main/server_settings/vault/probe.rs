//! Read-only ESP-IDF 6.2 NVS discovery. Mounting with a guessed key can
//! cause IDF to mark entries corrupt and repair them in place.
use super::{
    LAST_SLOT, NAMESPACE, Slot, derive_keys, esp_partition_find_first, esp_partition_read, inspect,
};
use alloc::vec::Vec;
use core::ffi::{CStr, c_int, c_void};
use zeroize::Zeroizing;

const SIZE: usize = 0x6000; // Both voice NVS partitions in partitions.csv.
const PAGE: usize = 4096;
const ENTRY: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Area {
    Missing,
    Empty,
    Initialized,
    Occupied,
    Matched(u8),
}

unsafe extern "C" {
    fn esp_aes_xts_init(ctx: *mut c_void);
    fn esp_aes_xts_free(ctx: *mut c_void);
    fn esp_aes_xts_setkey_dec(ctx: *mut c_void, key: *const u8, bits: u32) -> c_int;
    fn esp_aes_crypt_xts(
        ctx: *mut c_void,
        mode: c_int,
        len: usize,
        tweak: *const u8,
        input: *const u8,
        output: *mut u8,
    ) -> c_int;
}

pub(super) fn area(name: &CStr, saved: Option<u8>) -> Result<Area, &'static str> {
    let part = unsafe { esp_partition_find_first(1, 2, name.as_ptr()) };
    if part.is_null() {
        return Ok(Area::Missing);
    }
    let mut data = Zeroizing::new(Vec::new());
    data.try_reserve_exact(SIZE)
        .map_err(|_| "Storage check needs memory")?;
    data.resize(SIZE, 0);
    if unsafe { esp_partition_read(part, 0, data.as_mut_ptr(), SIZE) } != 0 {
        return Err("Cannot inspect key partition");
    }
    classify(&data, |bytes| {
        let mut matched = None;
        for id in 0..=LAST_SLOT {
            if saved.is_some_and(|s| s != id) || inspect(id) != Slot::ProtectedHmac {
                continue;
            }
            if matches_key(bytes, id)? {
                if matched.is_some() {
                    return Err("Multiple matching eFuse keys");
                }
                matched = Some(id);
            }
        }
        Ok(matched)
    })
}

fn classify(
    data: &[u8],
    lookup: impl FnOnce(&[u8]) -> Result<Option<u8>, &'static str>,
) -> Result<Area, &'static str> {
    if data.len() != SIZE {
        return Err("Incomplete storage check");
    }
    let mut state = Area::Empty;
    for page in data.chunks_exact(PAGE) {
        if page.iter().all(|&b| b == 0xff) {
            continue;
        }
        if !valid_header(page) {
            return Ok(Area::Occupied);
        }
        if page[32..].iter().any(|&b| b != 0xff) {
            state = Area::Occupied;
        } else if state == Area::Empty {
            state = Area::Initialized;
        }
    }
    if state == Area::Occupied
        && let Some(id) = lookup(data)?
    {
        return Ok(Area::Matched(id));
    }
    Ok(state)
}

// Same reflected CRC-32 as esp_rom_crc32_le(0xffffffff, ...).
fn crc(bytes: impl Iterator<Item = u8>) -> [u8; 4] {
    let mut value = 0u32;
    for b in bytes {
        value ^= b as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ if value & 1 == 1 { 0xedb88320 } else { 0 };
        }
    }
    (!value).to_le_bytes()
}

fn valid_header(page: &[u8]) -> bool {
    matches!(page[..4], [0xfe | 0xfc | 0xf8, 0xff, 0xff, 0xff])
        && page[8] == 0xfe
        && page[28..32] == crc(page[4..28].iter().copied())
}

fn is_namespace(entry: &[u8; ENTRY]) -> bool {
    // Namespace definitions have index zero, type U8, span one.
    entry[..3] == [0, 1, 1]
        && entry[8..24].starts_with(NAMESPACE.to_bytes_with_nul())
        && (1..=254).contains(&entry[24])
        && entry[4..8] == crc(entry[..4].iter().chain(&entry[8..]).copied())
}

fn matches_key(data: &[u8], id: u8) -> Result<bool, &'static str> {
    let keys = derive_keys(id)?;
    // ESP-IDF 6.2 esp_aes_xts_context contains two 35-byte esp_aes_contexts.
    let mut storage = Zeroizing::new([0u32; 18]);
    let ctx = storage.as_mut_ptr().cast();
    unsafe { esp_aes_xts_init(ctx) };
    let result = if unsafe { esp_aes_xts_setkey_dec(ctx, keys.as_ptr().cast(), 512) } != 0 {
        Err("Cannot check storage key")
    } else {
        find_namespace(data, |offset, encrypted, output| {
            // IDF encrypts each entry separately using the partition-relative
            // byte offset as the little-endian XTS data unit.
            let tweak = (offset as u128).to_le_bytes();
            if unsafe {
                esp_aes_crypt_xts(
                    ctx,
                    0,
                    ENTRY,
                    tweak.as_ptr(),
                    encrypted.as_ptr(),
                    output.as_mut_ptr(),
                )
            } != 0
            {
                return Err("Cannot check encrypted data");
            }
            Ok(())
        })
    };
    unsafe { esp_aes_xts_free(ctx) };
    result
}

fn find_namespace(
    data: &[u8],
    mut decrypt: impl FnMut(usize, &[u8], &mut [u8; ENTRY]) -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    let mut output = Zeroizing::new([0; ENTRY]);
    for (p, page) in data.chunks_exact(PAGE).enumerate() {
        if !valid_header(page) {
            continue;
        }
        for (i, encrypted) in page[64..].chunks_exact(ENTRY).enumerate() {
            // Two bits per entry. Only 0b10 is live.
            if (page[32 + i / 4] >> (2 * (i % 4))) & 3 != 2 {
                continue;
            }
            decrypt(p * PAGE + 64 + i * ENTRY, encrypted, &mut output)?;
            if is_namespace(&output) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    // Header and namespace record from ESP-IDF's v2 NVS generator.
    fn fixture() -> Vec<u8> {
        let mut data = vec![0xff; SIZE];
        data[0] = 0xfe;
        data[4..8].fill(0);
        data[8] = 0xfe;
        data[28..32].copy_from_slice(&[0x84, 0x2d, 0xba, 0xb9]);
        data
    }

    const NS: &[u8; ENTRY] =
        b"\x00\x01\x01\xff\xc1\xd3\x1e\xa7mosaic_voice\0\0\0\0\x01\xff\xff\xff\xff\xff\xff\xff";

    #[test]
    fn residual_data_never_counts_as_a_vault_or_as_erased_space() {
        let no_probe = |_: &[u8]| panic!("unrecognized data must not trigger key derivation");
        let mut data = vec![0xff; SIZE];
        assert_eq!(classify(&data, no_probe), Ok(Area::Empty));
        data[SIZE - 1] = 1;
        assert_eq!(classify(&data, no_probe), Ok(Area::Occupied));
        let mut data = fixture();
        assert_eq!(classify(&data, no_probe), Ok(Area::Initialized));
        data[28] ^= 1;
        assert_eq!(classify(&data, no_probe), Ok(Area::Occupied));
        assert!(classify(&data[..PAGE], no_probe).is_err());
    }

    #[test]
    fn only_a_live_decryptable_mosaic_namespace_with_a_valid_crc_matches() {
        let mut data = fixture();
        data[32] = 0xfc; // Erased first entry.
        data[33] = 0xfb; // Entry 5 is live.
        let matches = |entry: &[u8; ENTRY]| {
            find_namespace(&data, |offset, _, out| {
                assert_eq!(offset, 64 + 5 * ENTRY);
                out.copy_from_slice(entry);
                Ok(())
            })
            .unwrap()
        };
        assert!(matches(NS));
        let mut damaged = *NS;
        damaged[4] ^= 1;
        assert!(!matches(&damaged));
        assert!(!matches(&[0; ENTRY]));
        assert_eq!(classify(&data, |_| Ok(Some(3))), Ok(Area::Matched(3)));
        assert_eq!(classify(&data, |_| Ok(None)), Ok(Area::Occupied));
        assert!(classify(&data, |_| Err("read error")).is_err());
    }
}
