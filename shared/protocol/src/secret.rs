//! Per-phone credentials: 32 random bytes, hidden from display and debug output.

use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{decode_b64_32, encode_b64};

/// A credential of one phone. Never printed and wiped on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Secret([u8; 32]);

/// Error returned when credential text is malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SecretError {
    /// Text is not base64url for exactly 32 bytes.
    #[error("invalid secret")]
    Invalid,
}

impl Secret {
    /// Creates a secret from exactly 32 bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the raw bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Returns the SHA-256 hash stored by a helper.
    pub fn hash(&self) -> [u8; 32] {
        let digest = Sha256::digest(self.0);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    /// Compares two secrets in constant time.
    pub fn matches(&self, other: &Secret) -> bool {
        use subtle::ConstantTimeEq;
        bool::from(self.0.ct_eq(&other.0))
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl std::str::FromStr for Secret {
    type Err = SecretError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        decode_b64_32(text).map(Self).ok_or(SecretError::Invalid)
    }
}

impl serde::Serialize for Secret {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode_b64(&self.0))
    }
}

impl<'de> serde::Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SecretVisitor;

        impl serde::de::Visitor<'_> for SecretVisitor {
            type Value = Secret;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a base64url secret")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                decode_b64_32(value)
                    .map(Secret)
                    .ok_or_else(|| E::custom("invalid secret"))
            }
        }

        deserializer.deserialize_str(SecretVisitor)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_hash() {
        let secret = Secret::from_bytes([7u8; 32]);
        let text = encode_b64(secret.as_bytes());
        let parsed: Secret = text.parse().unwrap();
        assert!(parsed.matches(&secret));
        assert_eq!(text.len(), 43);
        assert_eq!(
            secret.hash(),
            [
                75, 176, 111, 142, 78, 58, 119, 21, 210, 1, 213, 115, 208, 170, 66, 55, 98, 229,
                93, 171, 214, 26, 44, 2, 39, 143, 165, 108, 198, 210, 148, 224
            ]
        );
    }

    #[test]
    fn rejects_wrong_length_and_padding() {
        assert_eq!("".parse::<Secret>().unwrap_err(), SecretError::Invalid);
        let short = encode_b64(&[1u8; 31]);
        assert_eq!(short.parse::<Secret>().unwrap_err(), SecretError::Invalid);
        let padded = format!("{}=", encode_b64(&[1u8; 32]));
        assert_eq!(padded.parse::<Secret>().unwrap_err(), SecretError::Invalid);
    }

    #[test]
    fn debug_hides_bytes() {
        let secret = Secret::from_bytes([0xAA; 32]);
        assert_eq!(format!("{secret:?}"), "Secret(..)");
    }

    #[test]
    fn serde_rejects_bad_length_without_input() {
        let text = "\"not-a-secret-AbCdEf\"";
        let err = serde_json::from_str::<Secret>(text)
            .unwrap_err()
            .to_string();
        assert!(!err.contains("not-a-secret"));
    }
}
