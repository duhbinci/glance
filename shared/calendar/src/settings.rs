//! Account settings, per-calendar choices and platform credential storage hooks.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::error::CalendarError;
use crate::model::{CalendarPref, ProviderKind};
use crate::secret::SecretString;

/// Current settings file schema version.
pub const SETTINGS_VERSION: u32 = 1;
/// Largest settings file read.
pub const MAX_SETTINGS_BYTES: usize = 512 * 1024;
/// Largest number of accounts.
pub const MAX_ACCOUNTS: usize = 32;

/// Default public Microsoft application id. Replace it per build or in settings.
pub const DEFAULT_MICROSOFT_CLIENT_ID: &str = match option_env!("GLANCE_MICROSOFT_CLIENT_ID") {
    Some(value) => value,
    None => "00000000-0000-0000-0000-000000000000",
};
/// Default OAuth redirect registered for the Android app.
pub const DEFAULT_MICROSOFT_REDIRECT_URI: &str = "glance://oauth/microsoft";
/// Default multi-tenant Microsoft authority.
pub const DEFAULT_MICROSOFT_TENANT: &str = "common";

/// Provider-specific non-secret configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderConfig {
    /// Microsoft Graph with browser PKCE sign-in.
    Microsoft {
        /// Tenant id or `common`.
        tenant: String,
        /// Redirect URI registered for the app.
        redirect_uri: String,
        /// Company-specific app id override.
        client_id: Option<String>,
    },
    /// CalDAV discovery and REPORT requests.
    CalDav {
        /// Server base URL, for example `https://caldav.icloud.com/`.
        server_url: String,
        /// Login name, usually the Apple ID or email address.
        username: String,
    },
    /// Read-only ICS URL. The URL lives in the credential vault; `url` only carries a
    /// legacy plaintext URL from older settings until [`migrate_ics_urls`] moves it.
    Ics {
        /// Legacy plaintext feed URL, migrated to the vault on load.
        #[serde(rename = "url", default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// Calendar accounts already on the phone.
    Device,
}

/// Last sync result for an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AccountStatus {
    /// Account is usable; last_sync is absent before its first sync.
    Ready {
        /// Time of the last successful sync.
        last_sync: Option<Timestamp>,
    },
    /// Token or password expired; other accounts keep working.
    SignInAgain {
        /// Readable reason shown on the account.
        reason: Option<String>,
    },
    /// Other provider failure, kept readable and bounded.
    Error {
        /// Readable error message.
        message: String,
    },
}

impl Default for AccountStatus {
    fn default() -> Self {
        Self::Ready { last_sync: None }
    }
}

impl AccountStatus {
    /// Short status line for settings and the account badge.
    pub fn summary(&self) -> String {
        match self {
            Self::Ready { last_sync: None } => "Not synced yet".to_owned(),
            Self::Ready {
                last_sync: Some(at),
            } => format!(
                "Synced {}",
                at.to_zoned_datetime(jiff::tz::TimeZone::UTC).date()
            ),
            Self::SignInAgain { .. } => "Sign in again".to_owned(),
            Self::Error { message } => {
                let mut text: String = message.chars().take(120).collect();
                if text.trim().is_empty() {
                    text = "Sync failed".to_owned();
                }
                text
            }
        }
    }

    /// True when the account needs the user to sign in again.
    pub fn needs_sign_in(&self) -> bool {
        matches!(self, Self::SignInAgain { .. })
    }
}

/// One configured calendar account. Secrets live only in the vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSettings {
    /// Stable random account id.
    pub id: String,
    /// Display label such as `Work` or `Personal`.
    pub label: String,
    /// Provider kind; must match `config`.
    pub provider: ProviderKind,
    /// Whether sync is allowed.
    pub enabled: bool,
    /// Provider settings without secrets.
    pub config: ProviderConfig,
    /// Visibility and colour per calendar.
    pub calendars: Vec<CalendarPref>,
    /// Last known account status.
    pub status: AccountStatus,
}

impl AccountSettings {
    /// Creates a Microsoft account entry.
    pub fn microsoft(
        label: impl Into<String>,
        tenant: Option<String>,
    ) -> Result<Self, CalendarError> {
        let tenant = tenant.unwrap_or_else(|| DEFAULT_MICROSOFT_TENANT.to_owned());
        validate_text(&tenant, 128, "Microsoft tenant")?;
        let account = Self {
            id: new_account_id()?,
            label: validate_label(label.into())?,
            provider: ProviderKind::Microsoft,
            enabled: true,
            config: ProviderConfig::Microsoft {
                tenant,
                redirect_uri: DEFAULT_MICROSOFT_REDIRECT_URI.to_owned(),
                client_id: None,
            },
            calendars: Vec::new(),
            status: AccountStatus::default(),
        };
        Ok(account)
    }

    /// Creates a CalDAV account entry. The app-specific password goes in the vault.
    pub fn caldav(
        label: impl Into<String>,
        server_url: impl Into<String>,
        username: impl Into<String>,
    ) -> Result<Self, CalendarError> {
        let server_url = server_url.into();
        validate_url(&server_url, "CalDAV server URL")?;
        let username = username.into();
        validate_text(&username, 254, "CalDAV username")?;
        Ok(Self {
            id: new_account_id()?,
            label: validate_label(label.into())?,
            provider: ProviderKind::CalDav,
            enabled: true,
            config: ProviderConfig::CalDav {
                server_url,
                username,
            },
            calendars: Vec::new(),
            status: AccountStatus::default(),
        })
    }

    /// Creates an ICS link account entry. The feed URL goes in the vault.
    pub fn ics(label: impl Into<String>) -> Result<Self, CalendarError> {
        Ok(Self {
            id: new_account_id()?,
            label: validate_label(label.into())?,
            provider: ProviderKind::Ics,
            enabled: true,
            config: ProviderConfig::Ics { url: None },
            calendars: Vec::new(),
            status: AccountStatus::default(),
        })
    }

    /// Creates a device-calendar account entry.
    pub fn device(label: impl Into<String>) -> Result<Self, CalendarError> {
        Ok(Self {
            id: new_account_id()?,
            label: validate_label(label.into())?,
            provider: ProviderKind::Device,
            enabled: true,
            config: ProviderConfig::Device,
            calendars: Vec::new(),
            status: AccountStatus::default(),
        })
    }

    /// Returns the calendar preferences for the account.
    pub fn calendar_prefs(&self) -> &[CalendarPref] {
        &self.calendars
    }

    /// Updates one calendar's hidden and Home choices, creating a preference if missing.
    pub fn set_calendar_prefs(
        &mut self,
        calendar_id: &str,
        name: &str,
        color: Option<String>,
        hidden: bool,
        include_on_home: bool,
    ) -> Result<(), CalendarError> {
        validate_text(calendar_id, 512, "calendar id")?;
        validate_text(name, 256, "calendar name")?;
        if let Some(color) = &color {
            validate_color(color)?;
        }
        if let Some(existing) = self
            .calendars
            .iter_mut()
            .find(|pref| pref.calendar_id == calendar_id)
        {
            existing.name = name.to_owned();
            if color.is_some() {
                existing.color = color;
            }
            existing.hidden = hidden;
            existing.include_on_home = include_on_home;
        } else {
            if self.calendars.len() >= 256 {
                return Err(CalendarError::Storage(
                    "too many calendars on one account".to_owned(),
                ));
            }
            self.calendars.push(CalendarPref {
                calendar_id: calendar_id.to_owned(),
                name: name.to_owned(),
                color,
                hidden,
                include_on_home,
            });
        }
        Ok(())
    }
}

/// All settings saved on the phone. No tokens or passwords are stored here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Schema version for future migrations.
    pub schema_version: u32,
    /// Configured accounts.
    pub accounts: Vec<AccountSettings>,
    /// Optional replacement for the shipped Microsoft app id.
    pub microsoft_client_id: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_VERSION,
            accounts: Vec::new(),
            microsoft_client_id: None,
        }
    }
}

impl AppSettings {
    /// Loads settings from JSON. A missing file returns defaults, so a first launch works offline.
    pub fn load(path: &Path) -> Result<Self, CalendarError> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(CalendarError::Storage(error.to_string())),
        };
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(CalendarError::TooLarge);
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| CalendarError::Storage("settings file is not UTF-8".to_owned()))?;
        let settings: Self = serde_json::from_str(text)
            .map_err(|_| CalendarError::Storage("settings file is not valid".to_owned()))?;
        if settings.schema_version != SETTINGS_VERSION {
            return Err(CalendarError::Storage(
                "unsupported settings file version".to_owned(),
            ));
        }
        settings.validate()?;
        Ok(settings)
    }

    /// Saves settings atomically, creating the parent folder.
    pub fn save(&self, path: &Path) -> Result<(), CalendarError> {
        self.validate()?;
        let json = serde_json::to_vec(self)
            .map_err(|_| CalendarError::Storage("cannot encode settings".to_owned()))?;
        if json.len() > MAX_SETTINGS_BYTES {
            return Err(CalendarError::TooLarge);
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| CalendarError::Storage(error.to_string()))?;
        }
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, json)
            .map_err(|error| CalendarError::Storage(error.to_string()))?;
        std::fs::rename(&temporary, path)
            .map_err(|error| CalendarError::Storage(error.to_string()))?;
        Ok(())
    }

    /// Checks every account and setting before saving or after loading.
    pub fn validate(&self) -> Result<(), CalendarError> {
        if self.accounts.len() > MAX_ACCOUNTS {
            return Err(CalendarError::Storage("too many accounts".to_owned()));
        }
        let mut seen = Vec::new();
        for account in &self.accounts {
            validate_text(&account.id, 64, "account id")?;
            validate_label(account.label.clone())?;
            if seen.contains(&account.id) {
                return Err(CalendarError::Storage("duplicate account id".to_owned()));
            }
            seen.push(account.id.clone());
            match (&account.provider, &account.config) {
                (
                    ProviderKind::Microsoft,
                    ProviderConfig::Microsoft {
                        tenant,
                        redirect_uri,
                        ..
                    },
                ) => {
                    validate_text(tenant, 128, "Microsoft tenant")?;
                    validate_redirect_uri(redirect_uri)?;
                }
                (
                    ProviderKind::CalDav,
                    ProviderConfig::CalDav {
                        server_url,
                        username,
                    },
                ) => {
                    validate_url(server_url, "CalDAV server URL")?;
                    validate_text(username, 254, "CalDAV username")?;
                }
                (ProviderKind::Ics, ProviderConfig::Ics { url }) => {
                    if let Some(url) = url {
                        validate_url(url, "ICS link")?;
                    }
                }
                (ProviderKind::Device, ProviderConfig::Device) => {}
                _ => {
                    return Err(CalendarError::Storage(
                        "account provider and configuration do not match".to_owned(),
                    ));
                }
            }
            if account.calendars.len() > 256 {
                return Err(CalendarError::Storage("too many calendars".to_owned()));
            }
        }
        if let Some(client_id) = &self.microsoft_client_id {
            validate_text(client_id, 128, "Microsoft client id")?;
        }
        Ok(())
    }

    /// Adds an account, refusing duplicate ids or too many accounts.
    pub fn add_account(&mut self, account: AccountSettings) -> Result<(), CalendarError> {
        if self.accounts.len() >= MAX_ACCOUNTS {
            return Err(CalendarError::Storage("too many accounts".to_owned()));
        }
        if self
            .accounts
            .iter()
            .any(|existing| existing.id == account.id)
        {
            return Err(CalendarError::Storage("duplicate account id".to_owned()));
        }
        self.validate()?;
        self.accounts.push(account);
        self.validate()
    }

    /// Removes an account and returns whether it existed.
    pub fn remove_account(&mut self, id: &str) -> bool {
        let before = self.accounts.len();
        self.accounts.retain(|account| account.id != id);
        self.accounts.len() != before
    }

    /// Finds an account by id.
    pub fn account(&self, id: &str) -> Option<&AccountSettings> {
        self.accounts.iter().find(|account| account.id == id)
    }

    /// Finds a mutable account by id.
    pub fn account_mut(&mut self, id: &str) -> Option<&mut AccountSettings> {
        self.accounts.iter_mut().find(|account| account.id == id)
    }

    /// Uses the settings override when set, otherwise the shipped app id.
    pub fn microsoft_client_id(&self) -> &str {
        self.microsoft_client_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(DEFAULT_MICROSOFT_CLIENT_ID)
    }

    /// Sets or clears the Microsoft client id override.
    pub fn set_microsoft_client_id(
        &mut self,
        client_id: Option<String>,
    ) -> Result<(), CalendarError> {
        if let Some(value) = &client_id {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                self.microsoft_client_id = None;
                return Ok(());
            }
            validate_text(trimmed, 128, "Microsoft client id")?;
            if trimmed.chars().any(char::is_control) {
                return Err(CalendarError::Storage(
                    "Microsoft client id contains control characters".to_owned(),
                ));
            }
            self.microsoft_client_id = Some(trimmed.to_owned());
        } else {
            self.microsoft_client_id = None;
        }
        Ok(())
    }
}

/// Moves legacy plaintext ICS feed URLs from settings into the encrypted vault.
/// Returns how many accounts were migrated; the caller saves the settings afterwards.
pub fn migrate_ics_urls(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
) -> Result<usize, CalendarError> {
    let mut migrated = 0;
    for account in &mut settings.accounts {
        let url = match &account.config {
            ProviderConfig::Ics { url: Some(url) } => url.clone(),
            _ => continue,
        };
        let provider = crate::ics_link::IcsLinkProvider::new(url)?;
        vault.store(&account.id, &SecretString::new(provider.url().to_owned()))?;
        if let ProviderConfig::Ics { url } = &mut account.config {
            *url = None;
        }
        migrated += 1;
    }
    Ok(migrated)
}

/// Generates an opaque account id without using personal data.
pub fn new_account_id() -> Result<String, CalendarError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes)
        .map_err(|_| CalendarError::Storage("random source unavailable".to_owned()))?;
    let mut id = String::with_capacity(16);
    for byte in bytes {
        id.push_str(&format!("{byte:02x}"));
    }
    Ok(id)
}

fn validate_label(label: String) -> Result<String, CalendarError> {
    let trimmed = label.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > 64 || trimmed.chars().any(char::is_control) {
        return Err(CalendarError::Storage(
            "account label needs 1 to 64 characters".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn validate_text(text: &str, max_chars: usize, field: &str) -> Result<(), CalendarError> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > max_chars
        || trimmed.chars().any(char::is_control)
    {
        return Err(CalendarError::Storage(format!("{field} is not valid")));
    }
    Ok(())
}

fn validate_url(text: &str, field: &str) -> Result<(), CalendarError> {
    validate_text(text, 2048, field)?;
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .ok_or_else(|| CalendarError::Storage(format!("{field} must use http or https")))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty()
        || host.len() > 253
        || host.bytes().any(|byte| {
            !(byte.is_ascii_alphanumeric()
                || matches!(byte, b'.' | b'-' | b':' | b'[' | b']' | b'@'))
        })
    {
        return Err(CalendarError::Storage(format!(
            "{field} has an invalid host"
        )));
    }
    Ok(())
}

fn validate_redirect_uri(text: &str) -> Result<(), CalendarError> {
    validate_text(text, 2048, "Microsoft redirect URI")?;
    let Some((scheme, rest)) = text.split_once("://") else {
        return Err(CalendarError::Storage(
            "Microsoft redirect URI needs a scheme".to_owned(),
        ));
    };
    if scheme.is_empty()
        || !scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        || rest.is_empty()
    {
        return Err(CalendarError::Storage(
            "Microsoft redirect URI is not valid".to_owned(),
        ));
    }
    Ok(())
}

fn validate_color(color: &str) -> Result<(), CalendarError> {
    if color.len() == 7
        && color.starts_with('#')
        && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        Ok(())
    } else {
        Err(CalendarError::Storage(
            "calendar colour must be #rrggbb".to_owned(),
        ))
    }
}

/// Where OAuth tokens and app-specific passwords are stored.
pub trait CredentialVault {
    /// Stores or replaces the secret for one account.
    fn store(&mut self, account_id: &str, secret: &SecretString) -> Result<(), CalendarError>;
    /// Loads the secret for one account.
    fn load(&self, account_id: &str) -> Result<Option<SecretString>, CalendarError>;
    /// Removes a secret on sign-out.
    fn remove(&mut self, account_id: &str) -> Result<(), CalendarError>;
}

/// In-memory vault for standalone tests and desktop previews.
#[derive(Default)]
pub struct MemoryVault {
    entries: HashMap<String, SecretString>,
}

impl MemoryVault {
    /// Creates an empty vault.
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for MemoryVault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MemoryVault")
            .field("accounts", &self.entries.len())
            .finish()
    }
}

impl CredentialVault for MemoryVault {
    fn store(&mut self, account_id: &str, secret: &SecretString) -> Result<(), CalendarError> {
        self.entries.insert(account_id.to_owned(), secret.clone());
        Ok(())
    }

    fn load(&self, account_id: &str) -> Result<Option<SecretString>, CalendarError> {
        Ok(self.entries.get(account_id).cloned())
    }

    fn remove(&mut self, account_id: &str) -> Result<(), CalendarError> {
        self.entries.remove(account_id);
        Ok(())
    }
}

/// Slint-ready account row for the configuration screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRow {
    /// Stable account id used by callbacks.
    pub id: String,
    /// Account label.
    pub label: String,
    /// Provider name.
    pub provider: String,
    /// Status line such as `Sign in again`.
    pub status: String,
    /// True when the row should offer the sign-in action.
    pub needs_sign_in: bool,
    /// True when sync is enabled.
    pub enabled: bool,
    /// Calendar rows under this account.
    pub calendars: Vec<CalendarRow>,
}

/// Slint-ready calendar row for the configuration screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarRow {
    /// Account that owns the calendar, used by callbacks.
    pub account_id: String,
    /// Calendar id used by callbacks.
    pub id: String,
    /// Display name.
    pub name: String,
    /// `#rrggbb` colour, or empty string for the default.
    pub color: String,
    /// Hidden on all pages.
    pub hidden: bool,
    /// Included in Home's next-meeting tile.
    pub include_on_home: bool,
}

/// Slint-ready configuration screen model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsView {
    /// Account rows in configured order.
    pub accounts: Vec<AccountRow>,
    /// Effective Microsoft app id shown in the field.
    pub microsoft_client_id: String,
    /// Placeholder shown when no accounts exist.
    pub empty_hint: String,
}

impl SettingsView {
    /// Builds the configuration screen model without touching the network.
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            accounts: settings
                .accounts
                .iter()
                .map(|account| AccountRow {
                    id: account.id.clone(),
                    label: account.label.clone(),
                    provider: account.provider.label().to_owned(),
                    status: account.status.summary(),
                    needs_sign_in: account.status.needs_sign_in(),
                    enabled: account.enabled,
                    calendars: account
                        .calendars
                        .iter()
                        .map(|pref| CalendarRow {
                            account_id: account.id.clone(),
                            id: pref.calendar_id.clone(),
                            name: pref.name.clone(),
                            color: pref.color.clone().unwrap_or_default(),
                            hidden: pref.hidden,
                            include_on_home: pref.include_on_home,
                        })
                        .collect(),
                })
                .collect(),
            microsoft_client_id: settings.microsoft_client_id().to_owned(),
            empty_hint: "Add Microsoft, iCloud/CalDAV or an ICS link".to_owned(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_without_secrets() {
        let mut settings = AppSettings::default();
        let mut account =
            AccountSettings::caldav("iCloud", "https://caldav.icloud.com/", "user@example.test")
                .unwrap();
        account
            .set_calendar_prefs("work", "Work", Some("#c3262e".to_owned()), false, true)
            .unwrap();
        let id = account.id.clone();
        settings.add_account(account).unwrap();
        settings
            .set_microsoft_client_id(Some("11111111-2222-3333-4444-555555555555".to_owned()))
            .unwrap();

        let dir = std::env::temp_dir().join(format!(
            "glance-calendar-settings-{}-{}",
            std::process::id(),
            Timestamp::now().as_second()
        ));
        let path = dir.join("settings.json");
        settings.save(&path).unwrap();
        let loaded = AppSettings::load(&path).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(
            loaded.microsoft_client_id(),
            "11111111-2222-3333-4444-555555555555"
        );
        assert_eq!(loaded.account(&id).unwrap().calendars[0].name, "Work");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("password"));
        assert!(!text.contains("token"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_starts_empty_and_bad_inputs_are_refused() {
        let missing = std::env::temp_dir().join(format!(
            "glance-calendar-missing-{}.json",
            std::process::id()
        ));
        let settings = AppSettings::load(&missing).unwrap();
        assert!(settings.accounts.is_empty());
        assert_eq!(settings.microsoft_client_id(), DEFAULT_MICROSOFT_CLIENT_ID);

        assert!(AccountSettings::ics("Feed").is_ok());
        assert!(AccountSettings::ics("").is_err());
        assert!(AccountSettings::caldav("Bad", "https://example.test", "a\nb").is_err());
        let mut account = AccountSettings::ics("Feed").unwrap();
        assert!(
            account
                .set_calendar_prefs("id", "Name", Some("red".to_owned()), false, true)
                .is_err()
        );
        account
            .set_calendar_prefs("id", "Name", Some("#1e7a3a".to_owned()), true, false)
            .unwrap();
        assert!(account.calendars[0].hidden);
    }

    #[test]
    fn view_shows_sign_in_again_and_keeps_other_accounts() {
        let mut settings = AppSettings::default();
        let mut first =
            AccountSettings::microsoft("Work", Some("contoso.example".to_owned())).unwrap();
        first.status = AccountStatus::SignInAgain {
            reason: Some("expired".to_owned()),
        };
        let second = AccountSettings::ics("Family").unwrap();
        settings.add_account(first).unwrap();
        settings.add_account(second).unwrap();
        let view = SettingsView::from_settings(&settings);
        assert_eq!(view.accounts.len(), 2);
        assert!(view.accounts[0].needs_sign_in);
        assert_eq!(view.accounts[0].status, "Sign in again");
        assert!(!view.accounts[1].needs_sign_in);
    }

    #[test]
    fn legacy_ics_url_migrates_into_the_vault() {
        let dir = std::env::temp_dir().join(format!(
            "glance-calendar-migrate-{}-{}",
            std::process::id(),
            Timestamp::now().as_second()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = r#"{
            "schema_version": 1,
            "accounts": [{
                "id": "a0123456789abcdef",
                "label": "Holidays",
                "provider": "ics",
                "enabled": true,
                "config": {"type": "ics", "url": "https://example.test/private-token.ics"},
                "calendars": [],
                "status": {"state": "ready", "last_sync": null}
            }],
            "microsoft_client_id": null
        }"#;
        std::fs::write(&path, legacy).unwrap();
        let mut loaded = AppSettings::load(&path).unwrap();
        let mut vault = MemoryVault::new();
        assert_eq!(migrate_ics_urls(&mut loaded, &mut vault).unwrap(), 1);
        loaded.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("private-token"));
        assert!(matches!(
            &loaded.accounts[0].config,
            ProviderConfig::Ics { url: None }
        ));
        assert_eq!(
            vault.load("a0123456789abcdef").unwrap().unwrap().as_str(),
            "https://example.test/private-token.ics"
        );
        assert_eq!(migrate_ics_urls(&mut loaded, &mut vault).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vault_round_trip_and_debug_redaction() {
        let mut vault = MemoryVault::new();
        let secret = SecretString::new("app-specific-password");
        vault.store("account", &secret).unwrap();
        assert_eq!(
            vault.load("account").unwrap().unwrap().as_str(),
            "app-specific-password"
        );
        assert_eq!(format!("{vault:?}"), "MemoryVault { accounts: 1 }");
        vault.remove("account").unwrap();
        assert!(vault.load("account").unwrap().is_none());
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "glance-calendar-settings-{label}-{}-{}",
            std::process::id(),
            Timestamp::now().as_second()
        ))
    }

    #[test]
    fn account_status_summaries_and_flags() {
        assert_eq!(AccountStatus::default().summary(), "Not synced yet");
        assert!(!AccountStatus::default().needs_sign_in());
        let synced = AccountStatus::Ready {
            last_sync: Some("2026-12-16T10:00:00Z".parse().unwrap()),
        };
        assert_eq!(synced.summary(), "Synced 2026-12-16");
        let again = AccountStatus::SignInAgain { reason: None };
        assert_eq!(again.summary(), "Sign in again");
        assert!(again.needs_sign_in());
        assert_eq!(
            AccountStatus::Error {
                message: "   ".to_owned()
            }
            .summary(),
            "Sync failed"
        );
        assert_eq!(
            AccountStatus::Error {
                message: "x".repeat(200)
            }
            .summary()
            .len(),
            120
        );
    }

    #[test]
    fn account_constructors_validate_fields() {
        assert!(AccountSettings::microsoft("Work", Some("  ".to_owned())).is_err());
        assert!(AccountSettings::microsoft("Work", None).is_ok());
        assert!(AccountSettings::microsoft("", None).is_err());
        assert!(AccountSettings::caldav("iCloud", "ftp://x", "u").is_err());
        assert!(AccountSettings::caldav("iCloud", "https://x", "u").is_ok());
        let device = AccountSettings::device("Phone").unwrap();
        assert_eq!(device.provider, ProviderKind::Device);
        assert_eq!(device.calendar_prefs(), &[]);
        assert_eq!(device.status, AccountStatus::Ready { last_sync: None });
    }

    #[test]
    fn calendar_prefs_update_existing_and_cap_the_list() {
        let mut account = AccountSettings::ics("Feed").unwrap();
        account
            .set_calendar_prefs("id", "Name", Some("#112233".to_owned()), false, true)
            .unwrap();
        account
            .set_calendar_prefs("id", "New name", None, true, false)
            .unwrap();
        assert_eq!(account.calendars.len(), 1);
        assert_eq!(account.calendars[0].name, "New name");
        assert_eq!(account.calendars[0].color.as_deref(), Some("#112233"));
        assert!(account.calendars[0].hidden);
        for index in 0..255 {
            account
                .set_calendar_prefs(&format!("extra-{index}"), "Extra", None, false, true)
                .unwrap();
        }
        assert_eq!(account.calendars.len(), 256);
        assert!(
            account
                .set_calendar_prefs("overflow", "Overflow", None, false, true)
                .is_err()
        );
    }

    #[test]
    fn load_rejects_oversized_invalid_and_unsupported_files() {
        let dir = temp_dir("load-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, vec![b'a'; MAX_SETTINGS_BYTES + 1]).unwrap();
        assert!(matches!(
            AppSettings::load(&path),
            Err(CalendarError::TooLarge)
        ));
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(matches!(
            AppSettings::load(&path),
            Err(CalendarError::Storage(_))
        ));
        std::fs::write(&path, "{not json").unwrap();
        assert!(matches!(
            AppSettings::load(&path),
            Err(CalendarError::Storage(_))
        ));
        std::fs::write(
            &path,
            r#"{"schema_version":2,"accounts":[],"microsoft_client_id":null}"#,
        )
        .unwrap();
        assert!(matches!(
            AppSettings::load(&path),
            Err(CalendarError::Storage(_))
        ));
        std::fs::write(
            &path,
            r#"{"schema_version":1,"accounts":[{"id":"a","label":"A","provider":"ics","enabled":true,"config":{"type":"device"},"calendars":[],"status":{"state":"ready","last_sync":null}}],"microsoft_client_id":null}"#,
        )
        .unwrap();
        assert!(matches!(
            AppSettings::load(&path),
            Err(CalendarError::Storage(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_checks_account_shape_and_fields() {
        let mut settings = AppSettings::default();
        let mut account = AccountSettings::ics("Feed").unwrap();
        account.provider = ProviderKind::Microsoft;
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let account = AccountSettings::ics("Feed").unwrap();
        let mut settings = AppSettings::default();
        settings.accounts.push(account.clone());
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let mut account = AccountSettings::ics("Feed").unwrap();
        account.label = String::new();
        let mut settings = AppSettings::default();
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let mut account = AccountSettings::microsoft("Work", None).unwrap();
        account.config = ProviderConfig::Microsoft {
            tenant: String::new(),
            redirect_uri: "glance://oauth".to_owned(),
            client_id: None,
        };
        let mut settings = AppSettings::default();
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let mut settings = AppSettings::default();
        let mut account = AccountSettings::microsoft("Work", None).unwrap();
        account.config = ProviderConfig::Microsoft {
            tenant: "common".to_owned(),
            redirect_uri: "no-scheme".to_owned(),
            client_id: None,
        };
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let mut settings = AppSettings::default();
        let mut account = AccountSettings::ics("Feed").unwrap();
        account.config = ProviderConfig::Ics {
            url: Some("ftp://example.test/feed.ics".to_owned()),
        };
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let mut settings = AppSettings::default();
        let mut account = AccountSettings::device("Phone").unwrap();
        account.calendars = (0..257)
            .map(|index| CalendarPref {
                calendar_id: format!("c{index}"),
                name: "n".to_owned(),
                color: None,
                hidden: false,
                include_on_home: true,
            })
            .collect();
        settings.accounts.push(account);
        assert!(settings.validate().is_err());

        let settings = AppSettings {
            microsoft_client_id: Some("bad\nid".to_owned()),
            ..Default::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn add_account_enforces_limits_and_uniqueness() {
        let mut settings = AppSettings::default();
        for index in 0..MAX_ACCOUNTS {
            settings
                .add_account(AccountSettings::device(format!("Phone {index}")).unwrap())
                .unwrap();
        }
        assert!(
            settings
                .add_account(AccountSettings::device("Extra").unwrap())
                .is_err()
        );
        let mut settings = AppSettings::default();
        let account = AccountSettings::ics("Feed").unwrap();
        settings.add_account(account.clone()).unwrap();
        assert!(settings.add_account(account).is_err());
        assert!(!settings.remove_account("missing"));
        assert!(settings.account("missing").is_none());
        assert!(settings.account_mut("missing").is_none());
    }

    #[test]
    fn microsoft_client_id_override_trims_and_clears() {
        let mut settings = AppSettings::default();
        assert_eq!(settings.microsoft_client_id(), DEFAULT_MICROSOFT_CLIENT_ID);
        settings
            .set_microsoft_client_id(Some("   ".to_owned()))
            .unwrap();
        assert_eq!(settings.microsoft_client_id(), DEFAULT_MICROSOFT_CLIENT_ID);
        settings
            .set_microsoft_client_id(Some("  client  ".to_owned()))
            .unwrap();
        assert_eq!(settings.microsoft_client_id(), "client");
        assert_eq!(settings.microsoft_client_id, Some("client".to_owned()));
        settings.set_microsoft_client_id(None).unwrap();
        assert_eq!(settings.microsoft_client_id(), DEFAULT_MICROSOFT_CLIENT_ID);
        assert!(
            settings
                .set_microsoft_client_id(Some("bad\nvalue".to_owned()))
                .is_err()
        );
        settings.microsoft_client_id = Some("   ".to_owned());
        assert_eq!(settings.microsoft_client_id(), DEFAULT_MICROSOFT_CLIENT_ID);
    }

    #[test]
    fn view_maps_calendar_rows() {
        let mut settings = AppSettings::default();
        let mut account = AccountSettings::ics("Feed").unwrap();
        account
            .set_calendar_prefs("cal-1", "Work", Some("#112233".to_owned()), true, false)
            .unwrap();
        account
            .set_calendar_prefs("cal-2", "Home", None, false, true)
            .unwrap();
        settings.add_account(account).unwrap();
        let view = SettingsView::from_settings(&settings);
        let row = &view.accounts[0];
        assert_eq!(row.provider, "ICS link");
        assert_eq!(row.status, "Not synced yet");
        assert!(!row.needs_sign_in);
        assert!(row.enabled);
        assert_eq!(row.calendars.len(), 2);
        assert_eq!(row.calendars[0].account_id, row.id);
        assert_eq!(row.calendars[0].color, "#112233");
        assert_eq!(row.calendars[1].color, "");
        assert!(row.calendars[0].hidden);
        assert!(!row.calendars[0].include_on_home);
        assert_eq!(
            view.empty_hint,
            "Add Microsoft, iCloud/CalDAV or an ICS link"
        );
    }

    #[test]
    fn migrate_ics_urls_reports_invalid_links() {
        let mut settings = AppSettings::default();
        let mut account = AccountSettings::ics("Feed").unwrap();
        account.config = ProviderConfig::Ics {
            url: Some("not a url".to_owned()),
        };
        settings.accounts.push(account);
        let mut vault = MemoryVault::new();
        assert!(migrate_ics_urls(&mut settings, &mut vault).is_err());
    }

    #[test]
    fn save_reports_io_errors() {
        let dir = temp_dir("save-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"file").unwrap();
        // The parent path is a regular file, so creating the folder fails.
        let path = blocker.join("settings.json");
        let settings = AppSettings::default();
        assert!(matches!(
            settings.save(&path),
            Err(CalendarError::Storage(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_ids_are_short_hex() {
        let id = new_account_id().unwrap();
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(id, new_account_id().unwrap());
    }

    #[test]
    fn url_and_redirect_validation() {
        assert!(validate_url("https://example.test/path", "URL").is_ok());
        assert!(validate_url("ftp://example.test", "URL").is_err());
        assert!(validate_url("https://", "URL").is_err());
        assert!(validate_url("https://bad host/", "URL").is_err());
        assert!(validate_redirect_uri("glance://oauth/microsoft").is_ok());
        assert!(validate_redirect_uri("glance-oauth").is_err());
        assert!(validate_redirect_uri("://x").is_err());
        assert!(validate_redirect_uri("glance://").is_err());
        assert!(validate_redirect_uri("gla nce://x").is_err());
    }
}
