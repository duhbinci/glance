//! What the window's forms and lines mean, without any window: checking input and wording state.

use std::net::SocketAddr;
use std::path::PathBuf;

use crate::config::{Config, validate};
use crate::runtime::{Permissions, ProvisionKind, SecretStatus};

/// Kind combo entries, in order.
pub const KIND_LABELS: [&str; 6] = [
    "OpenCode Go API key",
    "GitHub token",
    "Calendar link (ICS)",
    "CalDAV account",
    "Claude key",
    "Other",
];
const KIND_CALDAV: usize = 3;
const KIND_OTHER: usize = 5;

/// Builds the provision kind and display name from the form.
pub fn build_kind(
    kind_index: usize,
    name: &str,
    server: &str,
    username: &str,
) -> Result<(ProvisionKind, Option<String>), String> {
    let name = name.trim();
    let label = (!name.is_empty()).then(|| name.to_string());
    if let Some(label) = &label
        && (label.chars().count() > 64 || label.chars().any(char::is_control))
    {
        return Err("The name can have at most 64 characters.".to_string());
    }
    let kind = match kind_index {
        0 => ProvisionKind::OpencodeApiKey,
        1 => ProvisionKind::GithubToken,
        2 => ProvisionKind::CalendarIcsUrl,
        KIND_CALDAV => {
            let server = server.trim();
            let username = username.trim();
            if server.is_empty() || username.is_empty() {
                return Err("A CalDAV account needs a server and a username.".to_string());
            }
            ProvisionKind::Caldav {
                server: server.to_string(),
                username: username.to_string(),
            }
        }
        4 => ProvisionKind::ClaudeApiKey,
        KIND_OTHER => {
            let Some(identifier) = label else {
                return Err(
                    "For Other, enter a name such as weather.api-key (letters, digits, . _ -)."
                        .to_string(),
                );
            };
            let kind = ProvisionKind::Generic { name: identifier };
            if !kind.is_valid() {
                return Err(
                    "For Other, the name must be an identifier such as weather.api-key."
                        .to_string(),
                );
            }
            return Ok((kind, None));
        }
        _ => return Err("Choose what kind of secret this is.".to_string()),
    };
    if !kind.is_valid() {
        return Err("The server or username is too long.".to_string());
    }
    Ok((kind, label))
}

/// Name under which a sent secret is kept on this PC: its kind, then the user's name for it.
/// Sending the same one again replaces it.
pub fn stored_name(kind: &ProvisionKind, label: Option<&str>) -> String {
    let (base, label) = match kind {
        ProvisionKind::OpencodeApiKey => ("opencode-key", label),
        ProvisionKind::GithubToken => ("github-token", label),
        ProvisionKind::ClaudeApiKey => ("claude-key", label),
        ProvisionKind::CalendarIcsUrl => ("calendar-link", label),
        ProvisionKind::Caldav { username, .. } => ("caldav", label.or(Some(username))),
        ProvisionKind::Generic { name } => (name.as_str(), None),
        ProvisionKind::Unknown => ("secret", label),
    };
    // Only what a file name may hold; `valid_secret_name` has the rule.
    let label: String = label
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let label = label.trim_matches('-');
    let name = if label.is_empty() {
        base.to_string()
    } else {
        format!("{base}-{label}")
    };
    name.chars().take(64).collect()
}

/// What to show for one phone's answer.
pub fn status_label(status: &SecretStatus) -> String {
    match status {
        SecretStatus::Stored => "Stored".to_string(),
        SecretStatus::Rejected(reason) => {
            let reason = reason.trim();
            if reason.is_empty() || reason.eq_ignore_ascii_case("declined by user") {
                "Declined on phone".to_string()
            } else {
                format!("Declined on phone ({reason})")
            }
        }
        SecretStatus::NotPermitted => {
            "Phone can't receive secrets \u{2013} re-pair with 'Can receive secrets'".to_string()
        }
        SecretStatus::NotConnected => "Not connected".to_string(),
        SecretStatus::NoAnswer => "No answer".to_string(),
    }
}

/// The form's values.
pub struct FormValues {
    pub name: String,
    pub port: String,
    pub adb: String,
    pub media: bool,
    pub system: bool,
    pub usb: bool,
    pub tap: String,
}

/// Applies the form to `base` and validates the result.
pub fn apply_form(base: &Config, form: &FormValues) -> Result<Config, String> {
    let port: u16 = form
        .port
        .trim()
        .parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| "The port must be a number from 1 to 65535.".to_string())?;
    let adb = form.adb.trim();
    let tap = form.tap.trim();
    let mut config = base.clone();
    config.name = form.name.trim().to_string();
    config.port = port;
    config.adb = if adb.is_empty() {
        "adb".to_string()
    } else {
        adb.to_string()
    };
    config.modules.media = form.media;
    config.modules.system = form.system;
    config.adb_enabled = form.usb;
    config.claude_tap_file = (!tap.is_empty()).then(|| PathBuf::from(tap));
    validate(&config)?;
    Ok(config)
}

/// "Music, shortcuts, secrets", or "view only".
pub fn grants_text(permissions: &Permissions, provision: bool) -> String {
    let parts: Vec<&str> = [
        (permissions.media, "music"),
        (permissions.actions, "shortcuts"),
        (provision, "secrets"),
    ]
    .into_iter()
    .filter_map(|(granted, name)| granted.then_some(name))
    .collect();
    if parts.is_empty() {
        "view only".to_string()
    } else {
        parts.join(", ")
    }
}

/// How sharing is going, for the side bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// "good", "paused" or "bad": the colour of the dot.
    pub state: &'static str,
    pub title: &'static str,
    pub detail: String,
}

/// Words the state of the listener and the USB connection.
pub fn status(
    listen: Option<SocketAddr>,
    paused: bool,
    usb: bool,
    phones: &[(String, bool)],
    usb_error: Option<&str>,
    last_error: Option<&str>,
) -> Status {
    let new = |state, title, detail: String| Status {
        state,
        title,
        detail,
    };
    if paused {
        return new(
            "paused",
            "Paused",
            "Phones see nothing from this PC.".into(),
        );
    }
    if let Some(error) = last_error {
        return new("bad", "Something is wrong", error.to_string());
    }
    if listen.is_none() {
        return new("bad", "Not running", "See Settings and the log.".into());
    }
    if !usb {
        return new("paused", "USB is off", "Turn it on in Settings.".into());
    }
    if let Some(error) = usb_error {
        return new("bad", "USB is not working", error.to_string());
    }
    let ready = phones.iter().filter(|(_, reached)| *reached).count();
    match (phones.len(), ready) {
        (0, _) => new("good", "Ready", "No phone on USB.".into()),
        (_, 0) => new(
            "paused",
            "Connecting",
            "Setting up the phone on USB.".into(),
        ),
        (_, 1) => new("good", "Sharing", "1 phone on USB.".into()),
        (_, count) => new("good", "Sharing", format!("{count} phones on USB.")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn kinds_map_to_provision_kinds() {
        assert_eq!(
            build_kind(0, "", "", "").unwrap(),
            (ProvisionKind::OpencodeApiKey, None)
        );
        assert_eq!(
            build_kind(1, " Work ", "", "").unwrap(),
            (ProvisionKind::GithubToken, Some("Work".to_string()))
        );
        assert_eq!(
            build_kind(2, "", "", "").unwrap().0,
            ProvisionKind::CalendarIcsUrl
        );
        assert_eq!(
            build_kind(4, "", "", "").unwrap().0,
            ProvisionKind::ClaudeApiKey
        );
        assert_eq!(
            build_kind(3, "", "https://dav.example/", "me").unwrap().0,
            ProvisionKind::Caldav {
                server: "https://dav.example/".to_string(),
                username: "me".to_string()
            }
        );
        assert!(build_kind(3, "", "", "me").is_err());
        assert_eq!(
            build_kind(5, "weather.api-key", "", "").unwrap(),
            (
                ProvisionKind::Generic {
                    name: "weather.api-key".to_string()
                },
                None
            )
        );
        assert!(build_kind(5, "", "", "").is_err());
        assert!(build_kind(5, "has space", "", "").is_err());
    }

    #[test]
    fn stored_names_are_valid_file_names() {
        let caldav = ProvisionKind::Caldav {
            server: "https://dav.example/".to_string(),
            username: "me@example.com".to_string(),
        };
        let generic = ProvisionKind::Generic {
            name: "weather.api-key".to_string(),
        };
        let long = "x".repeat(64);
        for (kind, label, expected) in [
            (ProvisionKind::GithubToken, None, "github-token"),
            (
                ProvisionKind::GithubToken,
                Some("My work"),
                "github-token-My-work",
            ),
            (
                ProvisionKind::CalendarIcsUrl,
                Some("../\u{924}"),
                "calendar-link-..",
            ),
            (caldav, None, "caldav-me-example.com"),
            (generic, None, "weather.api-key"),
        ] {
            let name = stored_name(&kind, label);
            assert_eq!(name, expected);
            assert!(crate::secrets::valid_secret_name(&name));
        }
        let name = stored_name(&ProvisionKind::ClaudeApiKey, Some(&long));
        assert!(crate::secrets::valid_secret_name(&name));
    }

    #[test]
    fn statuses_have_labels() {
        assert_eq!(status_label(&SecretStatus::Stored), "Stored");
        assert_eq!(
            status_label(&SecretStatus::Rejected("declined by user".into())),
            "Declined on phone"
        );
        assert_eq!(status_label(&SecretStatus::NotConnected), "Not connected");
        assert_eq!(status_label(&SecretStatus::NoAnswer), "No answer");
        assert!(status_label(&SecretStatus::NotPermitted).contains("re-pair"));
    }

    fn values() -> FormValues {
        FormValues {
            name: " Desk PC ".to_string(),
            port: "47802".to_string(),
            adb: "".to_string(),
            media: true,
            system: false,
            usb: false,
            tap: "C:\\tap.json".to_string(),
        }
    }

    #[test]
    fn form_applies_and_validates() {
        let base = Config::with_defaults(PathBuf::from("C:\\data"));
        let config = apply_form(&base, &values()).unwrap();
        assert_eq!(config.name, "Desk PC");
        assert_eq!(config.port, 47802);
        assert_eq!(config.adb, "adb");
        assert!(!config.modules.system && config.modules.media);
        assert!(!config.adb_enabled);
        assert_eq!(config.claude_tap_file, Some(PathBuf::from("C:\\tap.json")));
        assert_eq!(config.data_dir, base.data_dir);

        let mut bad = values();
        bad.port = "0".to_string();
        assert!(apply_form(&base, &bad).is_err());
        bad.port = "70000".to_string();
        assert!(apply_form(&base, &bad).is_err());
        let mut empty_name = values();
        empty_name.name = "  ".to_string();
        assert!(apply_form(&base, &empty_name).is_err());
    }

    #[test]
    fn grants_are_listed() {
        let mut permissions = Permissions {
            view: true,
            media: true,
            actions: true,
        };
        assert_eq!(grants_text(&permissions, true), "music, shortcuts, secrets");
        permissions.media = false;
        permissions.actions = false;
        assert_eq!(grants_text(&permissions, false), "view only");
    }

    #[test]
    fn the_status_names_the_first_thing_to_fix() {
        let listen: Option<SocketAddr> = Some("127.0.0.1:47801".parse().unwrap());
        let phone = [("A1".to_string(), true)];
        let title = |listen, paused, usb, phones: &[_], usb_error, last| {
            status(listen, paused, usb, phones, usb_error, last).title
        };
        assert_eq!(title(listen, false, true, &phone, None, None), "Sharing");
        assert_eq!(title(listen, false, true, &[], None, None), "Ready");
        assert_eq!(title(None, false, true, &[], None, None), "Not running");
        assert_eq!(title(None, true, true, &[], None, Some("boom")), "Paused");
        assert_eq!(title(listen, false, false, &[], None, None), "USB is off");
        let broken = status(listen, false, true, &[], Some("adb not found"), None);
        assert_eq!(broken.title, "USB is not working");
        assert_eq!(broken.detail, "adb not found");
    }
}
