//! Versioned JSON messages, clock estimation and bounded decoding.

use std::collections::VecDeque;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::pairing::Proof;
use crate::provision::{
    MAX_PROVISION_ERROR_CHARS, ProvisionKind, SecretText, is_valid_provision_value,
};
use crate::secret::Secret;
use crate::{is_valid_ident, is_valid_name};

/// Current protocol version.
pub const PROTOCOL_VERSION: u16 = 1;
/// Oldest protocol version this build still speaks.
pub const MIN_PROTOCOL_VERSION: u16 = 1;
/// Maximum encoded client message size in bytes.
pub const MAX_CLIENT_BYTES: usize = 16 * 1024;
/// Maximum encoded server message size in bytes.
pub const MAX_SERVER_BYTES: usize = 256 * 1024;
/// Largest settings backup, as compact JSON. Leaves room for the rest of a client message.
pub const MAX_SETTINGS_BACKUP_BYTES: usize = 12 * 1024;
/// How long a command remains valid after the phone sends it.
pub const COMMAND_LIFETIME_MS: u64 = 5_000;
/// Extra allowance for clock-estimate error when checking a deadline.
pub const DEADLINE_SLACK_MS: u64 = 1_000;

/// Error from protocol version negotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum VersionError {
    /// The peer's highest supported version is older than our lowest.
    #[error("peer supports only older protocol versions")]
    PeerTooOld,
    /// The peer's lowest supported version is newer than our highest.
    #[error("peer requires a newer protocol version")]
    PeerTooNew,
    /// A version range is inverted.
    #[error("invalid protocol version range")]
    InvalidRange,
}

/// Negotiates the highest protocol version supported by both sides.
pub fn negotiate(theirs_min: u16, theirs_max: u16) -> Result<u16, VersionError> {
    negotiate_ranges(
        MIN_PROTOCOL_VERSION,
        PROTOCOL_VERSION,
        theirs_min,
        theirs_max,
    )
}

fn negotiate_ranges(
    our_min: u16,
    our_max: u16,
    theirs_min: u16,
    theirs_max: u16,
) -> Result<u16, VersionError> {
    if our_min > our_max || theirs_min > theirs_max {
        return Err(VersionError::InvalidRange);
    }
    if theirs_max < our_min {
        return Err(VersionError::PeerTooOld);
    }
    if theirs_min > our_max {
        return Err(VersionError::PeerTooNew);
    }
    Ok(our_max.min(theirs_max))
}

/// Encodes a helper clock reading for a WebSocket ping payload.
pub fn encode_clock(clock_ms: u64) -> [u8; 8] {
    clock_ms.to_be_bytes()
}

/// Decodes a helper clock reading from a WebSocket ping payload.
pub fn decode_clock(bytes: &[u8]) -> Option<u64> {
    let array: [u8; 8] = bytes.try_into().ok()?;
    Some(u64::from_be_bytes(array))
}

/// Estimates the helper clock from recent `helper - local` offsets.
///
/// The largest of the last six offsets is used because a delayed message only makes the
/// observed offset too small. Keeping six samples follows slow clock drift as old ones leave.
#[derive(Clone, Debug, Default)]
pub struct ClockEstimate {
    offsets: VecDeque<i128>,
}

impl ClockEstimate {
    /// Records one reading from a helper message and the local clock.
    pub fn sample(&mut self, helper_ms: u64, local_ms: u64) {
        if self.offsets.len() == 6 {
            self.offsets.pop_front();
        }
        self.offsets
            .push_back(i128::from(helper_ms) - i128::from(local_ms));
    }

    /// Returns the estimated helper clock for a local clock reading, if any sample exists.
    pub fn now(&self, local_ms: u64) -> Option<u64> {
        let offset = self.offsets.iter().copied().max()?;
        let estimated = i128::from(local_ms) + offset;
        u64::try_from(estimated).ok()
    }
}

/// Error from an invalid identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum IdentError {
    /// Identifier is not 1 to 64 lowercase identifier bytes starting with a letter.
    #[error("invalid identifier")]
    Invalid,
}

/// Validated helper, module or action id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Ident(String);

impl Ident {
    /// Parses and validates an identifier.
    pub fn parse(text: &str) -> Result<Self, IdentError> {
        if is_valid_ident(text) {
            Ok(Self(text.to_string()))
        } else {
            Err(IdentError::Invalid)
        }
    }

    /// Returns the identifier text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Ident {
    type Error = IdentError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if is_valid_ident(&value) {
            Ok(Self(value))
        } else {
            Err(IdentError::Invalid)
        }
    }
}

impl FromStr for Ident {
    type Err = IdentError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl fmt::Display for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Error from an invalid topic name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TopicError {
    /// Topic is not 1 to 64 lowercase topic bytes starting with a letter.
    #[error("invalid topic")]
    Invalid,
}

/// Validated feed topic name such as `system` or `docker`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Topic(String);

impl Topic {
    /// Parses and validates a topic name.
    pub fn parse(text: &str) -> Result<Self, TopicError> {
        if is_valid_ident(text) {
            Ok(Self(text.to_string()))
        } else {
            Err(TopicError::Invalid)
        }
    }

    /// Returns the topic name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Topic {
    type Error = TopicError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if is_valid_ident(&value) {
            Ok(Self(value))
        } else {
            Err(TopicError::Invalid)
        }
    }
}

impl FromStr for Topic {
    type Err = TopicError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Per-phone permissions. Missing fields mean false.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Permissions {
    /// May receive updates.
    pub view: bool,
    /// May control media.
    pub media: bool,
    /// May run helper actions.
    pub actions: bool,
}

/// Helper identity and version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperInfo {
    /// Random helper id.
    pub id: Ident,
    /// User-chosen display name.
    pub name: String,
    /// Helper build version.
    pub version: String,
}

/// A module description announced in `welcome`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    /// Module id.
    pub id: Ident,
    /// Topics the module publishes.
    pub topics: Vec<Topic>,
    /// Actions the module offers.
    pub actions: Vec<Action>,
}

/// An action description announced in `welcome`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    /// Action id.
    pub id: Ident,
    /// Human-readable action label.
    pub label: String,
}

/// Messages sent by the phone.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Signs in with an existing credential and subscribes to topics.
    Hello {
        /// Lowest protocol version the phone accepts.
        #[serde(rename = "minProtocol")]
        min_protocol: u16,
        /// Highest protocol version the phone accepts.
        #[serde(rename = "maxProtocol")]
        max_protocol: u16,
        /// Phone credential.
        credential: Secret,
        /// Initial topic subscriptions.
        topics: Vec<Topic>,
    },
    /// Pairs using a proof of the one-time code.
    Pair {
        /// Lowest protocol version the phone accepts.
        #[serde(rename = "minProtocol")]
        min_protocol: u16,
        /// Highest protocol version the phone accepts.
        #[serde(rename = "maxProtocol")]
        max_protocol: u16,
        /// Phone-chosen device name.
        #[serde(rename = "deviceName")]
        device_name: String,
        /// Proof of the pairing code for the certificate the phone saw.
        proof: Proof,
    },
    /// Replaces the phone's whole topic subscription set.
    Subscribe {
        /// Wanted topics.
        topics: Vec<Topic>,
    },
    /// Requests a module action before a deadline on the helper clock.
    Command {
        /// Command id chosen by the phone.
        id: u64,
        /// Target module id.
        module: Ident,
        /// Target action id.
        action: Ident,
        /// Latest allowed run time on this connection's helper clock.
        #[serde(rename = "deadlineMs")]
        deadline_ms: u64,
    },
    /// Answer to a `provision` message. Only sent to helpers that sent `provision`.
    ProvisionResult {
        /// Id from the `provision` message.
        id: u64,
        /// True when the phone stored the value.
        ok: bool,
        /// Readable reason on failure or refusal (never contains the value).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Keeps the phone's settings on the helper, or asks for the ones kept earlier. Only sent
    /// to helpers whose `welcome` has `settingsBackup`. Never carries keys or logins.
    SettingsBackup {
        /// Make and model, so that the helper can find them again after a reinstall.
        device: String,
        /// The settings to keep. Without them the helper answers with `settings_offer`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings: Option<serde_json::Value>,
    },
}

/// Messages sent by the helper.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Successful sign-in with helper information and the protocol version.
    Welcome {
        /// Agreed protocol version.
        protocol: u16,
        /// Helper clock for this connection.
        #[serde(rename = "clockMs")]
        clock_ms: u64,
        /// Helper identity.
        helper: HelperInfo,
        /// Modules the helper offers.
        modules: Vec<Module>,
        /// Permissions for this phone.
        #[serde(default)]
        permissions: Permissions,
        /// The helper understands `settings_backup`. Older ones close the connection on it.
        #[serde(rename = "settingsBackup", default, skip_serializing_if = "is_false")]
        settings_backup: bool,
    },
    /// Successful pairing with a new credential.
    Paired {
        /// New credential for this phone.
        credential: Secret,
        /// Helper proof of the pairing code for this certificate.
        proof: Proof,
        /// Helper identity.
        helper: HelperInfo,
        /// Permissions granted to this phone.
        #[serde(default)]
        permissions: Permissions,
    },
    /// One topic update with its age and lifetime.
    Update {
        /// Topic name.
        topic: Topic,
        /// Topic value.
        value: serde_json::Value,
        /// Age of the value when sent.
        #[serde(rename = "ageMs")]
        age_ms: u64,
        /// Lifetime after which the value is stale.
        #[serde(rename = "ttlMs")]
        ttl_ms: u64,
    },
    /// Result of a command.
    Result {
        /// Command id from the request.
        id: u64,
        /// Readable error on failure; omitted on success.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Helper refuses the connection.
    Refused {
        /// Why the helper refused.
        reason: RefusedReason,
    },
    /// Pushes a secret or setting to the phone. Only sent to phones paired with the
    /// provision permission. The phone answers with `provision_result`.
    Provision {
        /// Id chosen by the helper, echoed in `provision_result`.
        id: u64,
        /// Item schema version (see `PROVISION_SCHEMA`).
        schema: u16,
        /// What the value is.
        item: ProvisionKind,
        /// Optional user label, e.g. an account name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The secret value. At most 8 KiB.
        value: SecretText,
        /// Replace an existing value of the same kind and name.
        #[serde(default)]
        replace: bool,
        /// The phone must ask the user on screen before storing.
        #[serde(rename = "requiresConfirmation", default = "default_true")]
        requires_confirmation: bool,
    },
    /// Answer to a `settings_backup` without settings.
    SettingsOffer {
        /// The newest settings kept for this kind of phone, if there are any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings: Option<serde_json::Value>,
        /// Unix seconds when they were kept.
        #[serde(rename = "savedAt", default)]
        saved_at: u64,
    },
    /// A server message type added after this protocol version.
    #[serde(other)]
    Unknown,
}

fn default_true() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Reason a helper refused a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedReason {
    /// The credential is unknown or revoked.
    BadCredential,
    /// The pairing proof did not match.
    BadPairingCode,
    /// No pairing code is open.
    PairingClosed,
    /// No common protocol version.
    Version,
    /// The helper is busy.
    Busy,
    /// A refusal reason added after this protocol version.
    #[serde(other)]
    Unknown,
}

/// Error from decoding or encoding a message. Never carries input text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum DecodeError {
    /// Encoded text exceeds the message size limit.
    #[error("message is too large")]
    TooLarge,
    /// JSON is malformed or does not match the message schema.
    #[error("malformed message")]
    Malformed,
    /// More than 64 topics.
    #[error("too many topics")]
    TooManyTopics,
    /// More than 64 modules.
    #[error("too many modules")]
    TooManyModules,
    /// More than 64 actions in a module.
    #[error("too many actions")]
    TooManyActions,
    /// Device or helper name is invalid.
    #[error("invalid name")]
    InvalidName,
    /// Action label is invalid.
    #[error("invalid label")]
    InvalidLabel,
    /// Version text is invalid.
    #[error("invalid version text")]
    InvalidVersion,
    /// Command error text is too long.
    #[error("error text is too long")]
    ErrorTooLong,
    /// Provision item or value is invalid or too large.
    #[error("invalid provision item")]
    InvalidProvision,
    /// A settings backup is not an object or is too large.
    #[error("invalid settings backup")]
    InvalidSettings,
}

/// Decodes and validates one client message.
pub fn decode_client(text: &str) -> Result<ClientMessage, DecodeError> {
    if text.len() > MAX_CLIENT_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let message: ClientMessage = serde_json::from_str(text).map_err(|_| DecodeError::Malformed)?;
    validate_client(&message)?;
    Ok(message)
}

/// Decodes and validates one server message.
pub fn decode_server(text: &str) -> Result<ServerMessage, DecodeError> {
    if text.len() > MAX_SERVER_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let message: ServerMessage = serde_json::from_str(text).map_err(|_| DecodeError::Malformed)?;
    validate_server(&message)?;
    Ok(message)
}

/// Encodes and validates one client message.
pub fn encode_client(message: &ClientMessage) -> Result<String, DecodeError> {
    validate_client(message)?;
    let text = serde_json::to_string(message).map_err(|_| DecodeError::Malformed)?;
    if text.len() > MAX_CLIENT_BYTES {
        return Err(DecodeError::TooLarge);
    }
    Ok(text)
}

/// Encodes and validates one server message.
pub fn encode_server(message: &ServerMessage) -> Result<String, DecodeError> {
    validate_server(message)?;
    let text = serde_json::to_string(message).map_err(|_| DecodeError::Malformed)?;
    if text.len() > MAX_SERVER_BYTES {
        return Err(DecodeError::TooLarge);
    }
    Ok(text)
}

/// Maximum topics in a message.
pub const CLIENT_HELLO_TOPICS: usize = 64;

fn validate_client(message: &ClientMessage) -> Result<(), DecodeError> {
    match message {
        ClientMessage::Hello { topics, .. } | ClientMessage::Subscribe { topics } => {
            validate_topics(topics)
        }
        ClientMessage::Pair { device_name, .. } => validate_name(device_name),
        ClientMessage::Command { .. } => Ok(()),
        ClientMessage::ProvisionResult { error, .. } => match error {
            Some(text) if text.chars().count() > MAX_PROVISION_ERROR_CHARS => {
                Err(DecodeError::ErrorTooLong)
            }
            _ => Ok(()),
        },
        ClientMessage::SettingsBackup { device, settings } => {
            validate_name(device)?;
            validate_settings(settings.as_ref())
        }
    }
}

/// Settings are a bounded JSON object; what is in them is up to the phone.
fn validate_settings(settings: Option<&serde_json::Value>) -> Result<(), DecodeError> {
    match settings {
        Some(value)
            if !value.is_object() || value.to_string().len() > MAX_SETTINGS_BACKUP_BYTES =>
        {
            Err(DecodeError::InvalidSettings)
        }
        _ => Ok(()),
    }
}

fn validate_server(message: &ServerMessage) -> Result<(), DecodeError> {
    match message {
        ServerMessage::Welcome {
            helper, modules, ..
        } => {
            validate_helper(helper)?;
            if modules.len() > 64 {
                return Err(DecodeError::TooManyModules);
            }
            for module in modules {
                validate_topics(&module.topics)?;
                if module.actions.len() > 64 {
                    return Err(DecodeError::TooManyActions);
                }
                for action in &module.actions {
                    validate_label(&action.label)?;
                }
            }
            Ok(())
        }
        ServerMessage::Paired { helper, .. } => validate_helper(helper),
        ServerMessage::Update { .. } | ServerMessage::Refused { .. } => Ok(()),
        ServerMessage::Result { error, .. } => match error {
            Some(text) if text.chars().count() > 256 => Err(DecodeError::ErrorTooLong),
            _ => Ok(()),
        },
        ServerMessage::Provision {
            item, name, value, ..
        } => {
            if !item.is_valid() || !is_valid_provision_value(value) {
                return Err(DecodeError::InvalidProvision);
            }
            if let Some(name) = name {
                validate_name(name).map_err(|_| DecodeError::InvalidProvision)?;
            }
            Ok(())
        }
        ServerMessage::SettingsOffer { settings, .. } => validate_settings(settings.as_ref()),
        ServerMessage::Unknown => Ok(()),
    }
}

fn validate_topics(topics: &[Topic]) -> Result<(), DecodeError> {
    if topics.len() > 64 {
        Err(DecodeError::TooManyTopics)
    } else {
        Ok(())
    }
}

fn validate_helper(helper: &HelperInfo) -> Result<(), DecodeError> {
    validate_name(&helper.name)?;
    let version_len = helper.version.chars().count();
    if !(1..=32).contains(&version_len) {
        return Err(DecodeError::InvalidVersion);
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), DecodeError> {
    if is_valid_name(name) {
        Ok(())
    } else {
        Err(DecodeError::InvalidName)
    }
}

fn validate_label(label: &str) -> Result<(), DecodeError> {
    let len = label.chars().count();
    if (1..=64).contains(&len) {
        Ok(())
    } else {
        Err(DecodeError::InvalidLabel)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::encode_b64;
    use crate::pairing::PairingCode;

    fn secret() -> Secret {
        Secret::from_bytes([0u8; 32])
    }

    fn proof() -> Proof {
        Proof::from_bytes([0u8; 32])
    }

    fn helper_info() -> HelperInfo {
        HelperInfo {
            id: Ident::parse("h0123456789abcdef").unwrap(),
            name: "Test helper".to_string(),
            version: "0.1.0".to_string(),
        }
    }

    fn permissions() -> Permissions {
        Permissions {
            view: true,
            media: false,
            actions: true,
        }
    }

    fn topic(name: &str) -> Topic {
        Topic::parse(name).unwrap()
    }

    #[test]
    fn exact_client_json() {
        let hello = ClientMessage::Hello {
            min_protocol: 1,
            max_protocol: 1,
            credential: secret(),
            topics: vec![topic("system")],
        };
        assert_eq!(
            encode_client(&hello).unwrap(),
            "{\"type\":\"hello\",\"minProtocol\":1,\"maxProtocol\":1,\"credential\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\",\"topics\":[\"system\"]}"
        );

        let pair = ClientMessage::Pair {
            min_protocol: 1,
            max_protocol: 1,
            device_name: "Test phone".to_string(),
            proof: Proof::from_bytes([0u8; 32]),
        };
        assert_eq!(
            encode_client(&pair).unwrap(),
            "{\"type\":\"pair\",\"minProtocol\":1,\"maxProtocol\":1,\"deviceName\":\"Test phone\",\"proof\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}"
        );

        let subscribe = ClientMessage::Subscribe {
            topics: vec![topic("docker")],
        };
        assert_eq!(
            encode_client(&subscribe).unwrap(),
            "{\"type\":\"subscribe\",\"topics\":[\"docker\"]}"
        );

        let command = ClientMessage::Command {
            id: 7,
            module: Ident::parse("docker").unwrap(),
            action: Ident::parse("restart").unwrap(),
            deadline_ms: 1234,
        };
        assert_eq!(
            encode_client(&command).unwrap(),
            "{\"type\":\"command\",\"id\":7,\"module\":\"docker\",\"action\":\"restart\",\"deadlineMs\":1234}"
        );
        let _ = proof();
    }

    #[test]
    fn exact_server_json() {
        let welcome = ServerMessage::Welcome {
            protocol: 1,
            clock_ms: 1000,
            helper: helper_info(),
            modules: vec![Module {
                id: Ident::parse("system").unwrap(),
                topics: vec![topic("system")],
                actions: vec![Action {
                    id: Ident::parse("refresh").unwrap(),
                    label: "Refresh".to_string(),
                }],
            }],
            settings_backup: false,
            permissions: permissions(),
        };
        assert_eq!(
            encode_server(&welcome).unwrap(),
            "{\"type\":\"welcome\",\"protocol\":1,\"clockMs\":1000,\"helper\":{\"id\":\"h0123456789abcdef\",\"name\":\"Test helper\",\"version\":\"0.1.0\"},\"modules\":[{\"id\":\"system\",\"topics\":[\"system\"],\"actions\":[{\"id\":\"refresh\",\"label\":\"Refresh\"}]}],\"permissions\":{\"view\":true,\"media\":false,\"actions\":true}}"
        );

        let paired = ServerMessage::Paired {
            credential: secret(),
            proof: proof(),
            helper: helper_info(),
            permissions: permissions(),
        };
        assert_eq!(
            encode_server(&paired).unwrap(),
            "{\"type\":\"paired\",\"credential\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\",\"proof\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\",\"helper\":{\"id\":\"h0123456789abcdef\",\"name\":\"Test helper\",\"version\":\"0.1.0\"},\"permissions\":{\"view\":true,\"media\":false,\"actions\":true}}"
        );

        let update = ServerMessage::Update {
            topic: topic("system"),
            value: serde_json::json!({"host": "helper.example"}),
            age_ms: 120,
            ttl_ms: 10000,
        };
        assert_eq!(
            encode_server(&update).unwrap(),
            "{\"type\":\"update\",\"topic\":\"system\",\"value\":{\"host\":\"helper.example\"},\"ageMs\":120,\"ttlMs\":10000}"
        );

        let success = ServerMessage::Result { id: 7, error: None };
        assert_eq!(
            encode_server(&success).unwrap(),
            "{\"type\":\"result\",\"id\":7}"
        );
        let failure = ServerMessage::Result {
            id: 7,
            error: Some("no such action".to_string()),
        };
        assert_eq!(
            encode_server(&failure).unwrap(),
            "{\"type\":\"result\",\"id\":7,\"error\":\"no such action\"}"
        );

        let refused = ServerMessage::Refused {
            reason: RefusedReason::PairingClosed,
        };
        assert_eq!(
            encode_server(&refused).unwrap(),
            "{\"type\":\"refused\",\"reason\":\"pairing_closed\"}"
        );
    }

    #[test]
    fn client_round_trips() {
        let messages = vec![
            ClientMessage::Hello {
                min_protocol: 1,
                max_protocol: 2,
                credential: secret(),
                topics: vec![topic("system"), topic("docker.count")],
            },
            ClientMessage::Pair {
                min_protocol: 1,
                max_protocol: 1,
                device_name: "Living room phone".to_string(),
                proof: proof(),
            },
            ClientMessage::Subscribe { topics: Vec::new() },
            ClientMessage::Command {
                id: u64::MAX,
                module: Ident::parse("system").unwrap(),
                action: Ident::parse("refresh").unwrap(),
                deadline_ms: u64::MAX,
            },
        ];
        for message in messages {
            let text = encode_client(&message).unwrap();
            let decoded = decode_client(&text).unwrap();
            assert_eq!(encode_client(&decoded).unwrap(), text);
        }
    }

    #[test]
    fn server_round_trips() {
        let messages = vec![
            ServerMessage::Welcome {
                protocol: 1,
                clock_ms: 42,
                helper: helper_info(),
                modules: Vec::new(),
                permissions: Permissions::default(),
                settings_backup: false,
            },
            ServerMessage::Paired {
                credential: secret(),
                proof: proof(),
                helper: helper_info(),
                permissions: permissions(),
            },
            ServerMessage::Update {
                topic: topic("docker"),
                value: serde_json::json!([1, 2, 3]),
                age_ms: 0,
                ttl_ms: 30000,
            },
            ServerMessage::Result {
                id: 1,
                error: Some("failed".to_string()),
            },
            ServerMessage::Refused {
                reason: RefusedReason::Busy,
            },
        ];
        for message in messages {
            let text = encode_server(&message).unwrap();
            let decoded = decode_server(&text).unwrap();
            assert_eq!(encode_server(&decoded).unwrap(), text);
        }
    }

    #[test]
    fn unknown_message_reason_and_fields() {
        assert!(matches!(
            decode_server("{\"type\":\"future\",\"x\":1}").unwrap(),
            ServerMessage::Unknown
        ));
        assert!(matches!(
            decode_server("{\"type\":\"refused\",\"reason\":\"teapot\"}").unwrap(),
            ServerMessage::Refused {
                reason: RefusedReason::Unknown
            }
        ));
        let extra = "{\"type\":\"subscribe\",\"topics\":[],\"futureField\":true}";
        assert!(matches!(
            decode_client(extra).unwrap(),
            ClientMessage::Subscribe { topics } if topics.is_empty()
        ));
        let permissions = serde_json::from_str::<Permissions>("{\"view\":true}").unwrap();
        assert_eq!(
            permissions,
            Permissions {
                view: true,
                media: false,
                actions: false
            }
        );
    }

    #[test]
    fn topic_and_ident_validation() {
        assert!(Topic::parse("system").is_ok());
        assert!(Topic::parse("media.now_playing-2").is_ok());
        assert!(Topic::parse(&"a".repeat(64)).is_ok());
        assert!(Topic::parse(&"a".repeat(65)).is_err());
        assert!(Topic::parse("System").is_err());
        assert!(Topic::parse("1system").is_err());
        assert!(Topic::parse("").is_err());
        assert!(Topic::parse("sys/tem").is_err());
        assert!(Ident::parse("h0123456789abcdef").is_ok());
        assert!(Ident::parse("").is_err());
        assert!(Ident::parse("Upper").is_err());
    }

    #[test]
    fn message_limits_at_and_past() {
        let topics_64: Vec<Topic> = (0..64).map(|i| topic(&format!("t{i}"))).collect();
        let topics_65: Vec<Topic> = (0..65).map(|i| topic(&format!("t{i}"))).collect();
        assert!(
            encode_client(&ClientMessage::Subscribe {
                topics: topics_64.clone()
            })
            .is_ok()
        );
        assert_eq!(
            encode_client(&ClientMessage::Subscribe { topics: topics_65 }).unwrap_err(),
            DecodeError::TooManyTopics
        );

        let name_64 = "a".repeat(64);
        let name_65 = "a".repeat(65);
        assert!(
            encode_client(&ClientMessage::Pair {
                min_protocol: 1,
                max_protocol: 1,
                device_name: name_64,
                proof: proof(),
            })
            .is_ok()
        );
        assert_eq!(
            encode_client(&ClientMessage::Pair {
                min_protocol: 1,
                max_protocol: 1,
                device_name: name_65,
                proof: proof(),
            })
            .unwrap_err(),
            DecodeError::InvalidName
        );

        let module = |label: String| Module {
            id: Ident::parse("system").unwrap(),
            topics: vec![topic("system")],
            actions: vec![Action {
                id: Ident::parse("refresh").unwrap(),
                label,
            }],
        };
        let welcome = |modules: Vec<Module>| ServerMessage::Welcome {
            protocol: 1,
            clock_ms: 0,
            helper: helper_info(),
            modules,
            permissions: permissions(),
            settings_backup: false,
        };
        assert!(encode_server(&welcome(vec![module("a".repeat(64)); 64])).is_ok());
        assert_eq!(
            encode_server(&welcome(vec![module("ok".to_string()); 65])).unwrap_err(),
            DecodeError::TooManyModules
        );
        let mut too_many_actions = module("ok".to_string());
        too_many_actions.actions = vec![
            Action {
                id: Ident::parse("refresh").unwrap(),
                label: "Refresh".to_string(),
            };
            65
        ];
        assert_eq!(
            encode_server(&welcome(vec![too_many_actions])).unwrap_err(),
            DecodeError::TooManyActions
        );
        assert_eq!(
            encode_server(&welcome(vec![module("a".repeat(65))])).unwrap_err(),
            DecodeError::InvalidLabel
        );

        let helper_version = |version: String| ServerMessage::Welcome {
            protocol: 1,
            clock_ms: 0,
            helper: HelperInfo {
                id: Ident::parse("h1").unwrap(),
                name: "Test helper".to_string(),
                version,
            },
            modules: Vec::new(),
            settings_backup: false,
            permissions: permissions(),
        };
        assert!(encode_server(&helper_version("v".repeat(32))).is_ok());
        assert_eq!(
            encode_server(&helper_version("v".repeat(33))).unwrap_err(),
            DecodeError::InvalidVersion
        );
        assert_eq!(
            encode_server(&helper_version(String::new())).unwrap_err(),
            DecodeError::InvalidVersion
        );

        let result = |error: Option<String>| ServerMessage::Result { id: 1, error };
        assert!(encode_server(&result(Some("e".repeat(256)))).is_ok());
        assert_eq!(
            encode_server(&result(Some("e".repeat(257)))).unwrap_err(),
            DecodeError::ErrorTooLong
        );
    }

    #[test]
    fn decoded_size_limits_checked_before_parsing() {
        let big_client = " ".repeat(MAX_CLIENT_BYTES + 1);
        assert_eq!(
            decode_client(&big_client).unwrap_err(),
            DecodeError::TooLarge
        );
        let big_server = " ".repeat(MAX_SERVER_BYTES + 1);
        assert_eq!(
            decode_server(&big_server).unwrap_err(),
            DecodeError::TooLarge
        );
        assert_eq!(
            decode_client(&" ".repeat(MAX_CLIENT_BYTES)).unwrap_err(),
            DecodeError::Malformed
        );
    }

    #[test]
    fn encode_limits_match_decode() {
        let huge_value = serde_json::Value::String("x".repeat(MAX_SERVER_BYTES));
        let update = ServerMessage::Update {
            topic: topic("system"),
            value: huge_value,
            age_ms: 0,
            ttl_ms: 1,
        };
        assert_eq!(encode_server(&update).unwrap_err(), DecodeError::TooLarge);
        let huge_name = "x".repeat(MAX_CLIENT_BYTES);
        let pair = ClientMessage::Pair {
            min_protocol: 1,
            max_protocol: 1,
            device_name: huge_name,
            proof: proof(),
        };
        assert_eq!(encode_client(&pair).unwrap_err(), DecodeError::InvalidName);
    }

    #[test]
    fn decode_error_never_contains_input() {
        let input = "{\"type\":\"hello\",\"credential\":\"SUPER-SECRET-CREDENTIAL\"";
        let err = decode_client(input).unwrap_err();
        let text = format!("{err} {err:?}");
        assert!(!text.contains("SUPER-SECRET-CREDENTIAL"));
        assert_eq!(err, DecodeError::Malformed);
    }

    #[test]
    fn debug_hides_secrets_and_proofs() {
        let message = ClientMessage::Hello {
            min_protocol: 1,
            max_protocol: 1,
            credential: Secret::from_bytes([0xAB; 32]),
            topics: Vec::new(),
        };
        let debug = format!("{message:?}");
        let encoded = encode_b64(&[0xAB; 32]);
        assert!(!debug.contains(&encoded));
        assert!(debug.contains("Secret(..)"));
    }

    #[test]
    fn clock_bytes_are_big_endian() {
        assert_eq!(
            encode_clock(0x0102_0304_0506_0708),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(
            decode_clock(&[1, 2, 3, 4, 5, 6, 7, 8]),
            Some(0x0102_0304_0506_0708)
        );
        assert_eq!(decode_clock(&[0; 7]), None);
        assert_eq!(decode_clock(&[0; 9]), None);
    }

    #[test]
    fn clock_estimate_behaviour() {
        let mut estimate = ClockEstimate::default();
        assert_eq!(estimate.now(1000), None);

        estimate.sample(10_000, 1_000);
        assert_eq!(estimate.now(2_000), Some(11_000));

        estimate.sample(11_000, 2_000);
        assert_eq!(estimate.now(3_000), Some(12_000));

        // One late sample has a smaller offset and must not move the estimate.
        estimate.sample(11_500, 5_000);
        assert_eq!(estimate.now(6_000), Some(15_000));

        // A paused local clock is corrected by the next sample.
        estimate.sample(21_000, 6_000);
        assert_eq!(estimate.now(6_000), Some(21_000));

        // The old high offset stays until it leaves the six-sample window, then drift is followed.
        let mut drift = ClockEstimate::default();
        drift.sample(11_000, 1_000);
        for i in 0..6 {
            drift.sample(20_000 + i * 100, 11_000 + i * 100);
            if i < 5 {
                assert_eq!(drift.now(10_000), Some(20_000));
            }
        }
        assert_eq!(drift.now(10_000), Some(19_000));
    }

    #[test]
    fn negotiation_cases() {
        assert_eq!(negotiate(1, 1), Ok(1));
        assert_eq!(negotiate_range(1, 3, 2, 5), Ok(3));
        assert_eq!(negotiate_range(1, 3, 0, 1), Ok(1));
        assert_eq!(negotiate_range(2, 3, 1, 1), Err(VersionError::PeerTooOld));
        assert_eq!(negotiate_range(1, 2, 3, 4), Err(VersionError::PeerTooNew));
        assert_eq!(negotiate_range(1, 2, 3, 2), Err(VersionError::InvalidRange));
        assert_eq!(negotiate_range(2, 1, 1, 2), Err(VersionError::InvalidRange));
    }

    fn negotiate_range(
        our_min: u16,
        our_max: u16,
        theirs_min: u16,
        theirs_max: u16,
    ) -> Result<u16, VersionError> {
        negotiate_ranges(our_min, our_max, theirs_min, theirs_max)
    }

    #[test]
    fn pairing_code_does_not_leak_through_message_debug() {
        let code = PairingCode::parse("0123456789AB").unwrap();
        let proof = code.phone_proof(&[0u8; 32]);
        let message = ClientMessage::Pair {
            min_protocol: 1,
            max_protocol: 1,
            device_name: "Test phone".to_string(),
            proof,
        };
        let debug = format!("{message:?}");
        assert!(!debug.contains("0123-4567-89AB"));
        assert!(debug.contains("Proof(..)"));
    }

    #[test]
    fn settings_backups_round_trip_and_stay_bounded() {
        let settings = serde_json::json!({"schema": 3, "theme": "dusk"});
        let backup = |device: &str, settings| ClientMessage::SettingsBackup {
            device: device.to_string(),
            settings,
        };
        let text = encode_client(&backup("Xiaomi 211033MI", Some(settings.clone()))).unwrap();
        assert!(matches!(
            decode_client(&text).unwrap(),
            ClientMessage::SettingsBackup { settings: Some(value), .. } if value == settings
        ));
        assert_eq!(
            encode_client(&backup("Phone", None)).unwrap(),
            r#"{"type":"settings_backup","device":"Phone"}"#
        );
        let large = serde_json::json!({"x": "a".repeat(MAX_SETTINGS_BACKUP_BYTES)});
        for bad in [large, serde_json::json!("text")] {
            assert_eq!(
                encode_client(&backup("Phone", Some(bad))),
                Err(DecodeError::InvalidSettings)
            );
        }
        assert_eq!(
            encode_client(&backup("", None)),
            Err(DecodeError::InvalidName)
        );
    }

    #[test]
    fn a_welcome_from_an_older_helper_has_no_settings_backup() {
        let text = r#"{"type":"welcome","protocol":1,"clockMs":1,"helper":{"id":"h1","name":"PC","version":"0.4.4"},"modules":[]}"#;
        assert!(matches!(
            decode_server(text).unwrap(),
            ServerMessage::Welcome {
                settings_backup: false,
                ..
            }
        ));
    }
}
