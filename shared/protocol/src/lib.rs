//! Wire protocol, pairing codes and secrets shared by Glance apps and helpers.

pub mod message;
pub mod pairing;
pub mod provision;
pub mod secret;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub use message::{
    Action, CLIENT_HELLO_TOPICS, COMMAND_LIFETIME_MS, ClientMessage, ClockEstimate,
    DEADLINE_SLACK_MS, DecodeError, HelperInfo, Ident, IdentError, MAX_CLIENT_BYTES,
    MAX_SERVER_BYTES, MIN_PROTOCOL_VERSION, Module, PROTOCOL_VERSION, Permissions, RefusedReason,
    ServerMessage, Topic, TopicError, VersionError, decode_client, decode_clock, decode_server,
    encode_client, encode_clock, encode_server, negotiate,
};
pub use pairing::{PairingCode, PairingError, PairingOffer, Proof};
pub use provision::{
    MAX_PROVISION_VALUE_BYTES, PROVISION_SCHEMA, ProvisionKind, SecretText,
    is_valid_provision_value,
};
pub use secret::{Secret, SecretError};

/// Decodes base64url text into exactly 32 bytes.
pub(crate) fn decode_b64_32(text: &str) -> Option<[u8; 32]> {
    if text.contains('=') {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    let array: [u8; 32] = bytes.try_into().ok()?;
    Some(array)
}

/// Encodes bytes as base64url without padding.
pub(crate) fn encode_b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Validates an identifier or topic name. This is the single validator for both.
pub(crate) fn is_valid_ident(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'))
}

/// Returns true when a name has 1 to 64 trimmed characters and no control characters.
pub(crate) fn is_valid_name(text: &str) -> bool {
    if text.chars().any(char::is_control) {
        return false;
    }
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    (1..=64).contains(&count)
}
