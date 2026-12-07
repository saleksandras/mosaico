//! A fresh, self-signed P-256 leaf for each five-minute QR session.
//! Only the certificate fingerprint crosses from the server task to LVGL.
use alloc::{format, vec::Vec};
use chrono::{DateTime, Datelike, Timelike};
use core::net::Ipv4Addr;
use p256::{
    SecretKey,
    ecdsa::{Signature, SigningKey, signature::Signer},
    pkcs8::{
        EncodePrivateKey, EncodePublicKey, SecretDocument,
        der::{Encode, Tag, asn1::AnyRef},
    },
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(super) struct Identity {
    pub cert: Vec<u8>,
    pub key: SecretDocument,
}

impl Identity {
    pub fn generate(ip: Ipv4Addr) -> Option<Self> {
        unsafe extern "C" {
            fn esp_fill_random(buf: *mut u8, size: usize);
            fn time(out: *mut i64) -> i64;
            fn wifi_station_is_connected() -> bool;
        }
        if !unsafe { wifi_station_is_connected() } {
            return None;
        }
        let mut seed = Zeroizing::new([0u8; 32]);
        unsafe { esp_fill_random(seed.as_mut_ptr(), seed.len()) };
        Self::issue(ip, unsafe { time(core::ptr::null_mut()) }, &seed)
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::digest(&self.cert).into()
    }

    fn issue(ip: Ipv4Addr, now: i64, seed: &[u8; 32]) -> Option<Self> {
        let key = SecretKey::from_slice(seed).ok()?;
        let public = key.public_key().to_public_key_der().ok()?;
        let mut serial = Sha256::digest(public.as_bytes());
        serial[0] = (serial[0] & 0x7f) | 1;
        // RFC 5280 TBSCertificate. The only subject alternative name is the
        // actual station address. No CA capability or persistent signing key.
        const ALG: &[u8] = b"\x30\x0a\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x02"; // ecdsa-with-SHA256
        const NAME: &[u8] = b"\x30\x11\x31\x0f\x30\x0d\x06\x03\x55\x04\x03\x0c\x06Mosaic";
        let validity = sequence(&[&utc(now.checked_sub(300)?)?, &utc(now.checked_add(3600)?)?])?;
        let san = sequence(&[
            b"\x06\x03\x55\x1d\x11\x04\x08\x30\x06\x87\x04",
            &ip.octets(),
        ])?;
        let extensions = sequence(&[
            b"\x30\x0c\x06\x03\x55\x1d\x13\x01\x01\xff\x04\x02\x30\x00", // CA=false
            b"\x30\x0e\x06\x03\x55\x1d\x0f\x01\x01\xff\x04\x04\x03\x02\x07\x80", // digitalSignature
            b"\x30\x13\x06\x03\x55\x1d\x25\x04\x0c\x30\x0a\x06\x08\x2b\x06\x01\x05\x05\x07\x03\x01", // serverAuth
            &san,
        ])?;
        let body = sequence(&[
            b"\xa0\x03\x02\x01\x02",
            &field(0x02, &serial[..16])?,
            ALG,
            NAME,
            &validity,
            NAME,
            public.as_bytes(),
            &field(0xa3, &extensions)?,
        ])?;
        let signature: Signature = SigningKey::from(&key).try_sign(&body).ok()?;
        let bits = field(0x03, &[&[0u8][..], signature.to_der().as_bytes()].concat())?;
        Some(Self {
            cert: sequence(&[&body, ALG, &bits])?,
            key: key.to_pkcs8_der().ok()?,
        })
    }
}

fn field(tag: u8, bytes: &[u8]) -> Option<Vec<u8>> {
    AnyRef::new(Tag::try_from(tag).ok()?, bytes)
        .ok()?
        .to_der()
        .ok()
}
fn sequence(fields: &[&[u8]]) -> Option<Vec<u8>> {
    field(0x30, &fields.concat())
}
fn utc(unix: i64) -> Option<Vec<u8>> {
    let t = DateTime::from_timestamp(unix, 0)?;
    if !(2024..2050).contains(&t.year()) {
        return None;
    }
    field(
        0x17,
        format!(
            "{:02}{:02}{:02}{:02}{:02}{:02}Z",
            t.year() % 100,
            t.month(),
            t.day(),
            t.hour(),
            t.minute(),
            t.second()
        )
        .as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::{
        ecdsa::signature::Verifier,
        pkcs8::{
            DecodePrivateKey,
            der::{Decode, Reader, SliceReader},
        },
    };

    #[test]
    fn each_certificate_matches_its_key_ip_and_fingerprint() {
        let ip = Ipv4Addr::new(192, 168, 1, 42);
        let a = Identity::issue(ip, 1800000000, &[1; 32]).unwrap();
        let b = Identity::issue(ip, 1800000000, &[2; 32]).unwrap();
        assert_ne!(a.fingerprint(), b.fingerprint());
        let cert = AnyRef::from_der(&a.cert).unwrap();
        let mut r = SliceReader::new(cert.value()).unwrap();
        let body = AnyRef::decode(&mut r).unwrap().to_der().unwrap();
        assert!(body.windows(6).any(|s| s == [0x87, 4, 192, 168, 1, 42]));
        let _algorithm = AnyRef::decode(&mut r).unwrap();
        let bits = AnyRef::decode(&mut r).unwrap();
        assert!(r.is_finished());
        let sig = Signature::from_der(&bits.value()[1..]).unwrap();
        let signer = SigningKey::from_pkcs8_der(a.key.as_bytes()).unwrap();
        assert!(signer.verifying_key().verify(&body, &sig).is_ok());
        let other = SigningKey::from_pkcs8_der(b.key.as_bytes()).unwrap();
        assert!(other.verifying_key().verify(&body, &sig).is_err());
    }

    #[test]
    fn invalid_time_or_empty_entropy_fails_closed() {
        assert!(Identity::issue(Ipv4Addr::LOCALHOST, 0, &[1; 32]).is_none());
        assert!(Identity::issue(Ipv4Addr::LOCALHOST, 1800000000, &[0; 32]).is_none());
    }
}
