//! Provisioning: the helper pushes a secret or setting (API key, calendar URL, CalDAV login)
//! to a paired phone over the already pinned TLS connection.
//!
//! Values are wrapped in [`SecretText`], which never prints and is wiped on drop.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::is_valid_ident;

/// Version of the provision item schema carried in each `provision` message.
pub const PROVISION_SCHEMA: u16 = 1;
/// Maximum value size in bytes.
pub const MAX_PROVISION_VALUE_BYTES: usize = 8 * 1024;
/// Maximum CalDAV server URL length in bytes.
pub const MAX_CALDAV_SERVER_BYTES: usize = 2048;
/// Maximum CalDAV user name length in bytes.
pub const MAX_CALDAV_USERNAME_BYTES: usize = 256;
/// Maximum error text length in characters in a `provision_result`.
pub const MAX_PROVISION_ERROR_CHARS: usize = 256;

/// Secret text such as an API key, token, password or a URL that may embed one.
/// Debug output is redacted; the buffer is zeroized on drop.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretText(String);

impl SecretText {
    /// Wraps text, taking ownership of the buffer.
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// Returns the secret text. Do not log it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Length in bytes (safe to log).
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns true when empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretText({} bytes)", self.0.len())
    }
}

impl Serialize for SecretText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SecretText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

/// What a provisioned value is. Serialized as an object tagged by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProvisionKind {
    /// OpenCode (Go) API key. Value: the key.
    OpencodeApiKey,
    /// GitHub token. Value: the token.
    GithubToken,
    /// Anthropic (Claude) API key. Value: the key.
    ClaudeApiKey,
    /// Calendar ICS subscription URL. Value: the URL (treated as secret).
    CalendarIcsUrl,
    /// CalDAV account. Value: the password.
    Caldav {
        /// Server URL (not secret, shown on the confirmation screen).
        server: String,
        /// User name.
        username: String,
    },
    /// Any other named secret. Value: the secret.
    Generic {
        /// Identifier-style name, e.g. `weather.api-key`.
        name: String,
    },
    /// A kind added after this build; the phone should refuse it with an error.
    #[serde(other)]
    Unknown,
}

impl ProvisionKind {
    /// Short stable label safe to log and show.
    pub fn label(&self) -> &'static str {
        match self {
            Self::OpencodeApiKey => "opencode_api_key",
            Self::GithubToken => "github_token",
            Self::ClaudeApiKey => "claude_api_key",
            Self::CalendarIcsUrl => "calendar_ics_url",
            Self::Caldav { .. } => "caldav",
            Self::Generic { .. } => "generic",
            Self::Unknown => "unknown",
        }
    }

    /// Checks field limits.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Caldav { server, username } => {
                !server.is_empty()
                    && server.len() <= MAX_CALDAV_SERVER_BYTES
                    && !server.chars().any(char::is_control)
                    && !username.is_empty()
                    && username.len() <= MAX_CALDAV_USERNAME_BYTES
                    && !username.chars().any(char::is_control)
            }
            Self::Generic { name } => is_valid_ident(name),
            _ => true,
        }
    }
}

/// Returns true when a provision value is within the size limit and not empty.
pub fn is_valid_provision_value(value: &SecretText) -> bool {
    (1..=MAX_PROVISION_VALUE_BYTES).contains(&value.len())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::message::{
        ClientMessage, DecodeError, ServerMessage, decode_client, decode_server, encode_client,
        encode_server,
    };

    fn provision(item: ProvisionKind, value: &str) -> ServerMessage {
        ServerMessage::Provision {
            id: 7,
            schema: PROVISION_SCHEMA,
            item,
            name: Some("Work".to_string()),
            value: SecretText::new(value.to_string()),
            replace: true,
            requires_confirmation: true,
        }
    }

    #[test]
    fn provision_round_trips_every_kind() {
        let kinds = [
            ProvisionKind::OpencodeApiKey,
            ProvisionKind::GithubToken,
            ProvisionKind::ClaudeApiKey,
            ProvisionKind::CalendarIcsUrl,
            ProvisionKind::Caldav {
                server: "https://dav.example/".to_string(),
                username: "me".to_string(),
            },
            ProvisionKind::Generic {
                name: "weather.api-key".to_string(),
            },
        ];
        for kind in kinds {
            let text = encode_server(&provision(kind.clone(), "s3cr3t")).unwrap();
            match decode_server(&text).unwrap() {
                ServerMessage::Provision {
                    id,
                    schema,
                    item,
                    name,
                    value,
                    replace,
                    requires_confirmation,
                } => {
                    assert_eq!(id, 7);
                    assert_eq!(schema, PROVISION_SCHEMA);
                    assert_eq!(item, kind);
                    assert_eq!(name.as_deref(), Some("Work"));
                    assert_eq!(value.expose(), "s3cr3t");
                    assert!(replace && requires_confirmation);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn wire_shape_is_stable() {
        let text = encode_server(&provision(ProvisionKind::GithubToken, "x")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["type"], "provision");
        assert_eq!(value["item"]["kind"], "github_token");
        assert_eq!(value["requiresConfirmation"], true);
        // Missing confirmation flag defaults to true; unknown kind decodes as Unknown.
        let text =
            r#"{"type":"provision","id":1,"schema":2,"item":{"kind":"future","x":1},"value":"v"}"#;
        match decode_server(text).unwrap() {
            ServerMessage::Provision {
                item,
                requires_confirmation,
                replace,
                ..
            } => {
                assert_eq!(item, ProvisionKind::Unknown);
                assert!(requires_confirmation);
                assert!(!replace);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn value_limits() {
        let max = "a".repeat(MAX_PROVISION_VALUE_BYTES);
        assert!(encode_server(&provision(ProvisionKind::GithubToken, &max)).is_ok());
        let over = "a".repeat(MAX_PROVISION_VALUE_BYTES + 1);
        assert_eq!(
            encode_server(&provision(ProvisionKind::GithubToken, &over)).err(),
            Some(DecodeError::InvalidProvision)
        );
        assert_eq!(
            encode_server(&provision(ProvisionKind::GithubToken, "")).err(),
            Some(DecodeError::InvalidProvision)
        );
        let bad_generic = ProvisionKind::Generic {
            name: "Not Ident".to_string(),
        };
        assert!(encode_server(&provision(bad_generic, "v")).is_err());
        let bad_dav = ProvisionKind::Caldav {
            server: String::new(),
            username: "me".to_string(),
        };
        assert!(encode_server(&provision(bad_dav, "v")).is_err());
    }

    #[test]
    fn debug_never_shows_value() {
        let message = provision(ProvisionKind::ClaudeApiKey, "sk-very-secret");
        let text = format!("{message:?}");
        assert!(!text.contains("sk-very-secret"));
        assert!(text.contains("14 bytes"));
    }

    #[test]
    fn provision_result_round_trips_and_limits() {
        let ok = ClientMessage::ProvisionResult {
            id: 3,
            ok: true,
            error: None,
        };
        let text = encode_client(&ok).unwrap();
        assert_eq!(text, r#"{"type":"provision_result","id":3,"ok":true}"#);
        assert!(matches!(
            decode_client(&text).unwrap(),
            ClientMessage::ProvisionResult {
                id: 3,
                ok: true,
                error: None
            }
        ));
        let long = ClientMessage::ProvisionResult {
            id: 3,
            ok: false,
            error: Some("x".repeat(MAX_PROVISION_ERROR_CHARS + 1)),
        };
        assert_eq!(encode_client(&long).err(), Some(DecodeError::ErrorTooLong));
    }
}
