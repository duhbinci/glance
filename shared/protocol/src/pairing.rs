//! Pairing codes, proofs and the `glance://pair` URI.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use hmac::{Hmac, Mac};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::message::Ident;
use crate::{decode_b64_32, encode_b64, is_valid_name};

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const MAX_URI_BYTES: usize = 1024;

const VALUE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
const ADDRESS_SET: &AsciiSet = &VALUE_SET.remove(b':').remove(b'[').remove(b']');

/// Error from parsing or building a pairing code or offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PairingError {
    /// The code is not 12 valid Crockford base32 characters.
    #[error("invalid pairing code")]
    InvalidCode,
    /// The URI is longer than 1024 bytes.
    #[error("pairing URI is too long")]
    UriTooLong,
    /// The URI does not start with `glance://pair`.
    #[error("invalid pairing URI scheme")]
    InvalidScheme,
    /// A parameter is malformed.
    #[error("malformed pairing parameter")]
    InvalidParameter,
    /// A percent escape is incomplete or not hexadecimal.
    #[error("invalid percent encoding")]
    InvalidPercentEncoding,
    /// A decoded value is not UTF-8.
    #[error("invalid UTF-8 in pairing URI")]
    InvalidUtf8,
    /// A required parameter is missing.
    #[error("missing parameter {0}")]
    MissingParameter(&'static str),
    /// A parameter appears more than once.
    #[error("repeated parameter {0}")]
    RepeatedParameter(&'static str),
    /// The version is not supported.
    #[error("unsupported pairing URI version")]
    UnsupportedVersion,
    /// The helper id is invalid.
    #[error("invalid helper id")]
    InvalidId,
    /// The helper name is invalid.
    #[error("invalid helper name")]
    InvalidName,
    /// One address is invalid.
    #[error("invalid helper address")]
    InvalidAddress,
    /// There are no addresses or more than eight.
    #[error("pairing URI must have 1 to 8 addresses")]
    InvalidAddressCount,
    /// The certificate fingerprint is invalid.
    #[error("invalid certificate fingerprint")]
    InvalidFingerprint,
    /// The proof bytes do not form a valid proof.
    #[error("invalid proof")]
    InvalidProof,
}

/// One-time pairing code: 12 Crockford base32 characters holding 60 random bits.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct PairingCode([u8; 12]);

impl PairingCode {
    /// Builds a code from the low 60 bits of a caller-supplied random value.
    pub fn from_random(random: u64) -> Self {
        let mut out = [0u8; 12];
        for (i, slot) in out.iter_mut().enumerate() {
            let shift = 55 - 5 * i;
            let index = ((random >> shift) & 0x1f) as usize;
            *slot = CROCKFORD[index];
        }
        Self(out)
    }

    /// Formats the code as `XXXX-XXXX-XXXX`.
    pub fn display(&self) -> String {
        let bytes = self.0;
        format!(
            "{}-{}-{}",
            std::str::from_utf8(&bytes[0..4]).unwrap_or(""),
            std::str::from_utf8(&bytes[4..8]).unwrap_or(""),
            std::str::from_utf8(&bytes[8..12]).unwrap_or("")
        )
    }

    /// Parses a typed code, ignoring spaces and hyphens and accepting look-alike letters.
    pub fn parse(text: &str) -> Result<Self, PairingError> {
        let mut out = [0u8; 12];
        let mut count = 0usize;
        for ch in text.chars() {
            if ch == ' ' || ch == '-' {
                continue;
            }
            if count == 12 || !ch.is_ascii() {
                return Err(PairingError::InvalidCode);
            }
            let upper = ch.to_ascii_uppercase();
            let normalized = match upper {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let Some(index) = CROCKFORD.iter().position(|b| *b == normalized as u8) else {
                return Err(PairingError::InvalidCode);
            };
            out[count] = CROCKFORD[index];
            count += 1;
        }
        if count != 12 {
            return Err(PairingError::InvalidCode);
        }
        Ok(Self(out))
    }

    /// Computes the phone's proof for the certificate fingerprint it sees.
    pub fn phone_proof(&self, fingerprint: &[u8; 32]) -> Proof {
        self.proof(b"glance pair phone v1\0", fingerprint)
    }

    /// Computes the helper's proof for the certificate fingerprint it sees.
    pub fn helper_proof(&self, fingerprint: &[u8; 32]) -> Proof {
        self.proof(b"glance pair helper v1\0", fingerprint)
    }

    // On the typed route the phone cannot know the fingerprint beforehand. Someone in the
    // middle has another certificate, so the proof they receive is useless at the real helper,
    // and 60 bits cannot be searched within the two minutes the code lives.
    fn proof(&self, prefix: &[u8], fingerprint: &[u8; 32]) -> Proof {
        Proof(hmac_sha256(&self.0, &[prefix, fingerprint]))
    }
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PairingCode(..)")
    }
}

/// A 32-byte HMAC proof that both sides know the pairing code.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Proof([u8; 32]);

impl Proof {
    /// Builds a proof from its raw bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the raw proof bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Compares two proofs in constant time.
    pub fn matches(&self, other: &Proof) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Proof(..)")
    }
}

impl FromStr for Proof {
    type Err = PairingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        decode_b64_32(text)
            .map(Self)
            .ok_or(PairingError::InvalidProof)
    }
}

impl serde::Serialize for Proof {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode_b64(&self.0))
    }
}

impl<'de> serde::Deserialize<'de> for Proof {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProofVisitor;

        impl serde::de::Visitor<'_> for ProofVisitor {
            type Value = Proof;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a base64url proof")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                decode_b64_32(value)
                    .map(Proof)
                    .ok_or_else(|| E::custom("invalid proof"))
            }
        }

        deserializer.deserialize_str(ProofVisitor)
    }
}

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else {
        // HMAC accepts keys of any length; this fallback only satisfies the API's Result.
        return hmac_sha256_manual(key, parts);
    };
    for part in parts {
        mac.update(part);
    }
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn hmac_sha256_manual(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut normalized = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        normalized[..32].copy_from_slice(&digest);
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for i in 0..64 {
        inner_pad[i] ^= normalized[i];
        outer_pad[i] ^= normalized[i];
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    for part in parts {
        inner.update(part);
    }
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// What a phone needs to pair with a helper, either from a QR code or typed address and code.
#[derive(Clone)]
pub struct PairingOffer {
    /// Helper id.
    pub helper_id: Ident,
    /// Helper display name.
    pub name: String,
    /// Addresses to try in order.
    pub addresses: Vec<String>,
    /// SHA-256 of the helper's certificate DER bytes.
    pub fingerprint: [u8; 32],
    /// One-time pairing code.
    pub code: PairingCode,
}

impl std::fmt::Debug for PairingOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingOffer")
            .field("helper_id", &self.helper_id)
            .field("name", &self.name)
            .field("addresses", &self.addresses)
            .field("fingerprint", &self.fingerprint)
            .field("code", &self.code)
            .finish()
    }
}

impl PairingOffer {
    /// Serialises this offer as a `glance://pair` URI.
    pub fn to_uri(&self) -> Result<String, PairingError> {
        if !is_valid_name(&self.name) {
            return Err(PairingError::InvalidName);
        }
        if self.addresses.is_empty() || self.addresses.len() > 8 {
            return Err(PairingError::InvalidAddressCount);
        }
        for address in &self.addresses {
            if !is_valid_address(address) {
                return Err(PairingError::InvalidAddress);
            }
        }
        let mut uri = String::from("glance://pair?v=1&id=");
        uri.push_str(&encode_value(self.helper_id.as_str()));
        uri.push_str("&n=");
        uri.push_str(&encode_value(&self.name));
        for address in &self.addresses {
            uri.push_str("&a=");
            uri.push_str(&encode_address(address));
        }
        uri.push_str("&fp=");
        uri.push_str(&encode_b64(&self.fingerprint));
        uri.push_str("&c=");
        let code = self.code.display().replace('-', "");
        uri.push_str(&encode_value(&code));
        if uri.len() > MAX_URI_BYTES {
            return Err(PairingError::UriTooLong);
        }
        Ok(uri)
    }

    /// Parses a `glance://pair` URI from a QR code or typed input.
    pub fn parse(input: &str) -> Result<PairingOffer, PairingError> {
        if input.len() > MAX_URI_BYTES {
            return Err(PairingError::UriTooLong);
        }
        let query = if let Some(rest) = input.strip_prefix("glance://pair?") {
            rest
        } else if input == "glance://pair" {
            ""
        } else {
            return Err(PairingError::InvalidScheme);
        };

        let mut version = None;
        let mut id = None;
        let mut name = None;
        let mut addresses = Vec::new();
        let mut fingerprint = None;
        let mut code = None;

        for part in query.split('&') {
            if part.is_empty() {
                continue;
            }
            let Some((raw_key, raw_value)) = part.split_once('=') else {
                return Err(PairingError::InvalidParameter);
            };
            let key = percent_decode(raw_key)?;
            match key.as_str() {
                "v" => {
                    if version.is_some() {
                        return Err(PairingError::RepeatedParameter("v"));
                    }
                    let value = percent_decode(raw_value)?;
                    if value != "1" {
                        return Err(PairingError::UnsupportedVersion);
                    }
                    version = Some(value);
                }
                "id" => {
                    if id.is_some() {
                        return Err(PairingError::RepeatedParameter("id"));
                    }
                    id = Some(percent_decode(raw_value)?);
                }
                "n" => {
                    if name.is_some() {
                        return Err(PairingError::RepeatedParameter("n"));
                    }
                    name = Some(percent_decode(raw_value)?);
                }
                "a" => {
                    addresses.push(percent_decode(raw_value)?);
                }
                "fp" => {
                    if fingerprint.is_some() {
                        return Err(PairingError::RepeatedParameter("fp"));
                    }
                    fingerprint = Some(percent_decode(raw_value)?);
                }
                "c" => {
                    if code.is_some() {
                        return Err(PairingError::RepeatedParameter("c"));
                    }
                    code = Some(percent_decode(raw_value)?);
                }
                _ => {}
            }
        }

        let _version = version.ok_or(PairingError::MissingParameter("v"))?;
        let id_text = id.ok_or(PairingError::MissingParameter("id"))?;
        let name_text = name.ok_or(PairingError::MissingParameter("n"))?;
        if addresses.is_empty() {
            return Err(PairingError::MissingParameter("a"));
        }
        let fp_text = fingerprint.ok_or(PairingError::MissingParameter("fp"))?;
        let code_text = code.ok_or(PairingError::MissingParameter("c"))?;

        let helper_id = Ident::parse(&id_text).map_err(|_| PairingError::InvalidId)?;
        if !is_valid_name(&name_text) {
            return Err(PairingError::InvalidName);
        }
        if addresses.len() > 8 {
            return Err(PairingError::InvalidAddressCount);
        }
        for address in &addresses {
            if !is_valid_address(address) {
                return Err(PairingError::InvalidAddress);
            }
        }
        let fingerprint = decode_b64_32(&fp_text).ok_or(PairingError::InvalidFingerprint)?;
        let code = PairingCode::parse(&code_text).map_err(|_| PairingError::InvalidCode)?;

        Ok(PairingOffer {
            helper_id,
            name: name_text,
            addresses,
            fingerprint,
            code,
        })
    }
}

fn encode_value(value: &str) -> String {
    utf8_percent_encode(value, VALUE_SET).to_string()
}

fn encode_address(address: &str) -> String {
    utf8_percent_encode(address, ADDRESS_SET).to_string()
}

fn percent_decode(input: &str) -> Result<String, PairingError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(PairingError::InvalidPercentEncoding);
            }
            let hi = hex_value(bytes[i + 1]).ok_or(PairingError::InvalidPercentEncoding)?;
            let lo = hex_value(bytes[i + 2]).ok_or(PairingError::InvalidPercentEncoding)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| PairingError::InvalidUtf8)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn is_valid_address(address: &str) -> bool {
    if address.is_empty() || address.chars().any(char::is_whitespace) {
        return false;
    }
    let (host, port_text) = if let Some(rest) = address.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return false;
        };
        if host.contains('%') || Ipv6Addr::from_str(host).is_err() {
            return false;
        }
        let Some(port) = tail.strip_prefix(':') else {
            return false;
        };
        (host, port)
    } else {
        let Some((host, port)) = address.rsplit_once(':') else {
            return false;
        };
        if host.is_empty() || host.contains([':', '[', ']']) {
            return false;
        }
        let valid_host = if Ipv4Addr::from_str(host).is_ok() {
            true
        } else {
            is_valid_hostname(host)
        };
        if !valid_host {
            return false;
        }
        (host, port)
    };
    let _ = host;
    if port_text.is_empty() || !port_text.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    matches!(port_text.parse::<u16>(), Ok(1..=65535))
}

fn is_valid_hostname(host: &str) -> bool {
    if host.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.iter().any(|label| !is_valid_label(label)) {
        return false;
    }
    match labels.last() {
        Some(last) => !last.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

fn is_valid_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample_offer() -> PairingOffer {
        PairingOffer {
            helper_id: Ident::parse("h0123456789abcdef").unwrap(),
            name: "Test helper".to_string(),
            addresses: vec!["192.0.2.10:47800".to_string()],
            fingerprint: [0x5Au8; 32],
            code: PairingCode::from_random(0x0123_4567_89ab_cdef),
        }
    }

    #[test]
    fn code_round_trip_and_look_alikes() {
        let code = PairingCode::from_random(0);
        assert_eq!(code.display(), "0000-0000-0000");
        let spaced = "abc def-ghi jkm";
        let parsed = PairingCode::parse(spaced).unwrap();
        assert_eq!(parsed.display(), "ABCD-EFGH-1JKM");
        assert_eq!(
            PairingCode::parse("oOoO-IlIl-lLlL").unwrap().display(),
            "0000-1111-1111"
        );
        assert_eq!(
            PairingCode::parse(&code.display()).unwrap().display(),
            "0000-0000-0000"
        );
    }

    #[test]
    fn code_limits_and_bad_letters() {
        assert_eq!(
            PairingCode::parse("0000-0000-000").unwrap_err(),
            PairingError::InvalidCode
        );
        assert_eq!(
            PairingCode::parse("0000-0000-00000").unwrap_err(),
            PairingError::InvalidCode
        );
        assert_eq!(
            PairingCode::parse("0000-0000-000U").unwrap_err(),
            PairingError::InvalidCode
        );
        assert_eq!(
            PairingCode::parse("0000-0000-000é").unwrap_err(),
            PairingError::InvalidCode
        );
    }

    #[test]
    fn code_ignores_high_four_bits_of_random() {
        let low = PairingCode::from_random(0x0000_0000_0000_0001);
        let high = PairingCode::from_random(0xf000_0000_0000_0001);
        assert_eq!(low.display(), high.display());
    }

    #[test]
    fn display_format() {
        let code = PairingCode::from_random(0xffff_ffff_ffff_ffff);
        assert_eq!(code.display(), "ZZZZ-ZZZZ-ZZZZ");
        assert_eq!(code.display().len(), 14);
    }

    #[test]
    fn phone_and_helper_proofs_differ_and_depend_on_inputs() {
        let code = PairingCode::from_random(0x0123_4567_89ab_cdef);
        let fp = [1u8; 32];
        let phone = code.phone_proof(&fp);
        let helper = code.helper_proof(&fp);
        assert!(!phone.matches(&helper));
        assert!(phone.matches(&code.phone_proof(&fp)));
        assert!(!phone.matches(&code.phone_proof(&[2u8; 32])));
        let other_code = PairingCode::from_random(0x0123_4567_89ab_cdee);
        assert!(!phone.matches(&other_code.phone_proof(&fp)));
    }

    #[test]
    fn known_answer_proofs() {
        let code = PairingCode::parse("0123456789AB").unwrap();
        let fp = [0x11u8; 32];
        let phone = encode_b64(code.phone_proof(&fp).as_bytes());
        let helper = encode_b64(code.helper_proof(&fp).as_bytes());
        // Computed independently with openssl dgst -sha256 -mac HMAC -macopt hexkey:... .
        assert_eq!(phone, "dERAjdDae2ZuD6EfAcU1ZJmWN5yFGHnSFir65R6Cn3Q");
        assert_eq!(helper, "81SGxgL5jI1QK67BsRao2u62WS5knTDWk7CWBUPhD9U");
    }

    #[test]
    fn uri_round_trip_with_awkward_name_and_ipv6() {
        let mut offer = sample_offer();
        offer.name = "Test & = % + Café".to_string();
        offer.addresses = vec![
            "192.0.2.10:47800".to_string(),
            "[2001:db8::1]:47800".to_string(),
            "helper.example:47800".to_string(),
        ];
        let uri = offer.to_uri().unwrap();
        assert!(uri.contains("n=Test%20%26%20%3D%20%25%20%2B%20Caf%C3%A9"));
        assert!(uri.contains("a=[2001:db8::1]:47800"));
        assert!(!uri.contains("+ "));
        let parsed = PairingOffer::parse(&uri).unwrap();
        assert_eq!(parsed.helper_id, offer.helper_id);
        assert_eq!(parsed.name, offer.name);
        assert_eq!(parsed.addresses, offer.addresses);
        assert_eq!(parsed.fingerprint, offer.fingerprint);
        assert_eq!(parsed.code.display(), offer.code.display());
    }

    #[test]
    fn uri_order_and_unknown_parameters() {
        let offer = sample_offer();
        let uri = offer.to_uri().unwrap();
        let code = offer.code.display().replace('-', "");
        let fp = encode_b64(&offer.fingerprint);
        let reordered = format!(
            "glance://pair?c={code}&x=ignored&fp={fp}&a=192.0.2.10:47800&n=Test%20helper&id=h0123456789abcdef&v=1"
        );
        assert!(uri.contains(&code));
        let parsed = PairingOffer::parse(&reordered).unwrap();
        assert_eq!(parsed.name, "Test helper");
    }

    #[test]
    fn uri_errors() {
        let offer = sample_offer();
        let uri = offer.to_uri().unwrap();
        let code = offer.code.display().replace('-', "");
        let fp = encode_b64(&offer.fingerprint);

        assert_eq!(
            PairingOffer::parse(&"x".repeat(1025)).unwrap_err(),
            PairingError::UriTooLong
        );
        assert_eq!(
            PairingOffer::parse("https://example").unwrap_err(),
            PairingError::InvalidScheme
        );
        assert_eq!(
            PairingOffer::parse(&format!(
                "glance://pair?v=2&id=h1&n=N&a=192.0.2.1:1&fp={fp}&c={code}"
            ))
            .unwrap_err(),
            PairingError::UnsupportedVersion
        );
        assert_eq!(
            PairingOffer::parse(&format!(
                "glance://pair?v=1&n=N&a=192.0.2.1:1&fp={fp}&c={code}"
            ))
            .unwrap_err(),
            PairingError::MissingParameter("id")
        );
        assert_eq!(
            PairingOffer::parse(&format!(
                "glance://pair?v=1&id=h1&id=h2&n=N&a=192.0.2.1:1&fp={fp}&c={code}"
            ))
            .unwrap_err(),
            PairingError::RepeatedParameter("id")
        );
        assert_eq!(
            PairingOffer::parse(&format!("glance://pair?v=1&id=h1&n=N&fp={fp}&c={code}"))
                .unwrap_err(),
            PairingError::MissingParameter("a")
        );
        assert_eq!(
            PairingOffer::parse(&format!(
                "glance://pair?v=1&id=h1&n=N&a=192.0.2.1:1&c={code}"
            ))
            .unwrap_err(),
            PairingError::MissingParameter("fp")
        );
        assert_eq!(
            PairingOffer::parse(&format!(
                "glance://pair?v=1&id=h1&n=N&a=192.0.2.1:1&fp={fp}"
            ))
            .unwrap_err(),
            PairingError::MissingParameter("c")
        );
        assert_eq!(
            PairingOffer::parse(&uri.replace("Test%20helper", "Bad%00Name")).unwrap_err(),
            PairingError::InvalidName
        );
        assert_eq!(
            PairingOffer::parse(&uri.replace("192.0.2.10:47800", "192.0.2.10:0")).unwrap_err(),
            PairingError::InvalidAddress
        );
        assert_eq!(
            PairingOffer::parse(&uri.replace("h0123456789abcdef", "H0123456789abcdef"))
                .unwrap_err(),
            PairingError::InvalidId
        );
        assert_eq!(
            PairingOffer::parse(&uri.replace(&fp, "short")).unwrap_err(),
            PairingError::InvalidFingerprint
        );
        assert_eq!(
            PairingOffer::parse(&uri.replace(&code, "0000-0000-000U")).unwrap_err(),
            PairingError::InvalidCode
        );
        assert_eq!(
            PairingOffer::parse("glance://pair?id=%zz").unwrap_err(),
            PairingError::InvalidPercentEncoding
        );
        assert_eq!(
            PairingOffer::parse("glance://pair?v=1&id=%FF").unwrap_err(),
            PairingError::InvalidUtf8
        );
        assert_eq!(
            PairingOffer::parse("glance://pair?id").unwrap_err(),
            PairingError::InvalidParameter
        );
        let mut eight = offer.clone();
        eight.addresses = (1..=8).map(|i| format!("192.0.2.{i}:47800")).collect();
        let eight_uri = eight.to_uri().unwrap();
        assert_eq!(PairingOffer::parse(&eight_uri).unwrap().addresses.len(), 8);
        let mut too_many = offer.clone();
        too_many.addresses = vec!["192.0.2.1:1".to_string(); 9];
        assert_eq!(
            too_many.to_uri().unwrap_err(),
            PairingError::InvalidAddressCount
        );
        let mut bad_address = offer.clone();
        bad_address.addresses = vec!["192.0.2.1".to_string()];
        assert_eq!(
            bad_address.to_uri().unwrap_err(),
            PairingError::InvalidAddress
        );
        let mut bad_name = offer;
        bad_name.name = "   ".to_string();
        assert_eq!(bad_name.to_uri().unwrap_err(), PairingError::InvalidName);
    }

    #[test]
    fn proof_parse_rejects_bad_text_without_echo() {
        assert_eq!(
            "short".parse::<Proof>().unwrap_err(),
            PairingError::InvalidProof
        );
        let bad = "not-a-valid-proof-that-is-far-too-long-000000";
        let err = bad.parse::<Proof>().unwrap_err();
        assert_eq!(err, PairingError::InvalidProof);
        assert!(!format!("{err} {err:?}").contains(bad));
        let text = encode_b64(&[9u8; 32]);
        let proof: Proof = text.parse().unwrap();
        assert!(proof.matches(&Proof::from_bytes([9u8; 32])));
    }

    #[test]
    fn address_rules() {
        assert!(is_valid_address("192.0.2.1:1"));
        assert!(is_valid_address("192.0.2.1:65535"));
        assert!(is_valid_address("[2001:db8::1]:443"));
        assert!(is_valid_address("helper.example:80"));
        assert!(!is_valid_address("192.0.2.1:0"));
        assert!(!is_valid_address("192.0.2.1:65536"));
        assert!(!is_valid_address("192.0.2.1:+80"));
        assert!(!is_valid_address("[2001:db8::1%eth0]:443"));
        assert!(!is_valid_address("2001:db8::1:443"));
        assert!(!is_valid_address("-bad.example:1"));
        assert!(!is_valid_address("bad-.example:1"));
        assert!(!is_valid_address("999.1.1.1:1"));
        assert!(!is_valid_address("a..b:1"));
        let long_label = format!("{}.example:1", "a".repeat(64));
        assert!(!is_valid_address(&long_label));
    }

    #[test]
    fn debug_hides_code_and_proof() {
        let offer = sample_offer();
        let debug = format!("{offer:?}");
        assert!(debug.contains("PairingCode(..)"));
        let code = offer.code.display().replace('-', "");
        assert!(!debug.contains(&code));

        let code = PairingCode::from_random(0x1111_2222_3333_4444);
        let proof = code.phone_proof(&[3u8; 32]);
        let debug = format!("{proof:?}");
        assert_eq!(debug, "Proof(..)");
        assert!(!debug.contains(&encode_b64(proof.as_bytes())));
    }
}
