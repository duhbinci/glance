//! Adding accounts and sync orchestration across all calendar accounts.

use jiff::Timestamp;

use crate::caldav::{CalDavProvider, ICLOUD_CALDAV_URL};
use crate::error::CalendarError;
use crate::http::HttpTransport;
use crate::ics_link::IcsLinkProvider;
use crate::model::{CalendarInfo, CalendarPref, Event, ProviderKind, TimeRange, merge_events};
use crate::secret::SecretString;
use crate::settings::{AppSettings, CredentialVault, ProviderConfig};

/// ICS accounts use one synthetic calendar id.
pub const ICS_CALENDAR_ID: &str = "ics-feed";
const MAX_STORED_MESSAGE_CHARS: usize = 200;

/// Signs in to a CalDAV server and returns its calendars without changing settings.
pub fn check_caldav_account(
    transport: &dyn HttpTransport,
    server_url: &str,
    username: &str,
    password: &str,
) -> Result<Vec<CalendarInfo>, CalendarError> {
    let provider = CalDavProvider::new(server_url, username, password)?;
    Ok(provider
        .list_calendars(transport)?
        .into_iter()
        .map(|calendar| calendar.info)
        .collect())
}

/// Adds a CalDAV account using calendars already fetched with [`check_caldav_account`].
pub fn add_caldav_account_checked(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    label: &str,
    server_url: &str,
    username: &str,
    password: &str,
    calendars: &[CalendarInfo],
) -> Result<String, CalendarError> {
    let mut account = crate::settings::AccountSettings::caldav(label, server_url, username)?;
    account.label = validate_label_text(label)?;
    for calendar in calendars {
        account.set_calendar_prefs(
            &calendar.id,
            &calendar.name,
            calendar.color.clone(),
            false,
            true,
        )?;
    }
    let id = account.id.clone();
    settings.add_account(account)?;
    if let Err(error) = vault.store(&id, &SecretString::new(password.to_owned())) {
        settings.remove_account(&id);
        return Err(error);
    }
    Ok(id)
}

/// Adds a CalDAV account after verifying that discovery and login work.
pub fn add_caldav_account(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    transport: &dyn HttpTransport,
    label: &str,
    server_url: &str,
    username: &str,
    password: &str,
) -> Result<String, CalendarError> {
    let calendars = check_caldav_account(transport, server_url, username, password)?;
    add_caldav_account_checked(
        settings, vault, label, server_url, username, password, &calendars,
    )
}

/// Adds an ICS link account without requiring the network; the URL is stored in the vault and
/// sync reports feed errors later.
pub fn add_ics_account(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    label: &str,
    url: &str,
) -> Result<String, CalendarError> {
    let provider = IcsLinkProvider::new(url)?;
    let mut account = crate::settings::AccountSettings::ics(label)?;
    account.label = validate_label_text(label)?;
    let name = account.label.clone();
    account.set_calendar_prefs(ICS_CALENDAR_ID, &name, None, false, true)?;
    let id = account.id.clone();
    settings.add_account(account)?;
    if let Err(error) = vault.store(&id, &SecretString::new(provider.url().to_owned())) {
        settings.remove_account(&id);
        return Err(error);
    }
    Ok(id)
}

/// Adds a device-calendar account for Google accounts configured in Android settings.
pub fn add_device_account(
    settings: &mut AppSettings,
    label: &str,
) -> Result<String, CalendarError> {
    let mut account = crate::settings::AccountSettings::device(label)?;
    account.label = validate_label_text(label)?;
    let id = account.id.clone();
    settings.add_account(account)?;
    Ok(id)
}

/// Removes an account and forgets its secret.
pub fn remove_account(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    account_id: &str,
) -> bool {
    let _ = vault.remove(account_id);
    settings.remove_account(account_id)
}

/// Updates calendar visibility, colour and Home inclusion for one account.
pub fn set_calendar_prefs(
    settings: &mut AppSettings,
    account_id: &str,
    calendar_id: &str,
    name: &str,
    color: Option<String>,
    hidden: bool,
    include_on_home: bool,
) -> Result<(), CalendarError> {
    let account = settings
        .account_mut(account_id)
        .ok_or_else(|| CalendarError::Storage("account was not found".to_owned()))?;
    account.set_calendar_prefs(calendar_id, name, color, hidden, include_on_home)
}

/// Outcome for one account after sync, useful for settings status lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSyncResult {
    /// Account id.
    pub account_id: String,
    /// True when sync succeeded.
    pub ok: bool,
    /// Number of events fetched before hidden filtering.
    pub event_count: usize,
}

/// Combined sync result for all enabled accounts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncReport {
    /// Merged visible events for the calendar page.
    pub events: Vec<Event>,
    /// Merged events allowed on Home's next-meeting tile.
    pub home_events: Vec<Event>,
    /// Per-account outcomes including failures.
    pub accounts: Vec<AccountSyncResult>,
}

/// Syncs every enabled account, keeping failures isolated so other accounts still work.
pub fn sync_all(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    transport: &dyn HttpTransport,
    now: Timestamp,
    range: TimeRange,
) -> SyncReport {
    let ids: Vec<String> = settings
        .accounts
        .iter()
        .filter(|account| account.enabled)
        .map(|account| account.id.clone())
        .collect();
    let mut all_events = Vec::new();
    let mut accounts = Vec::new();
    for id in ids {
        match sync_account(settings, vault, transport, &id, now, range) {
            Ok(events) => {
                accounts.push(AccountSyncResult {
                    account_id: id,
                    ok: true,
                    event_count: events.len(),
                });
                all_events.extend(events);
            }
            Err(_) => {
                accounts.push(AccountSyncResult {
                    account_id: id,
                    ok: false,
                    event_count: 0,
                });
            }
        }
    }
    let visible: Vec<Event> = all_events
        .into_iter()
        .filter(|event| {
            event.is_visible()
                && !calendar_pref(settings, &event.account_id, &event.calendar_id)
                    .is_some_and(|pref| pref.hidden)
        })
        .collect();
    let home: Vec<Event> = visible
        .iter()
        .filter(|event| {
            calendar_pref(settings, &event.account_id, &event.calendar_id)
                .map(|pref| pref.include_on_home)
                .unwrap_or(true)
        })
        .cloned()
        .collect();
    SyncReport {
        events: merge_events(&visible, &[]),
        home_events: merge_events(&home, &[]),
        accounts,
    }
}

/// Syncs one account and updates its stored status.
pub fn sync_account(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    transport: &dyn HttpTransport,
    account_id: &str,
    now: Timestamp,
    range: TimeRange,
) -> Result<Vec<Event>, CalendarError> {
    let account = settings
        .account(account_id)
        .cloned()
        .ok_or_else(|| CalendarError::Storage("account was not found".to_owned()))?;
    let result = sync_account_inner(vault, transport, &account, range);
    match result {
        Ok((events, calendars)) => {
            if let Some(stored) = settings.account_mut(account_id) {
                if let Some(calendars) = calendars {
                    merge_calendar_prefs(stored, &calendars);
                }
                stored.status = crate::settings::AccountStatus::Ready {
                    last_sync: Some(now),
                };
            }
            Ok(events)
        }
        Err(error) => {
            if let Some(stored) = settings.account_mut(account_id) {
                stored.status = status_for_error(&error);
            }
            Err(error)
        }
    }
}

fn sync_account_inner(
    vault: &mut dyn CredentialVault,
    transport: &dyn HttpTransport,
    account: &crate::settings::AccountSettings,
    range: TimeRange,
) -> Result<(Vec<Event>, Option<Vec<CalendarInfo>>), CalendarError> {
    match (&account.provider, &account.config) {
        (ProviderKind::Device, ProviderConfig::Device) => Ok((Vec::new(), None)),
        (ProviderKind::Ics, ProviderConfig::Ics { .. }) => {
            let stored = vault
                .load(&account.id)?
                .ok_or(CalendarError::MissingSetting("ICS link is missing"))?;
            let provider = IcsLinkProvider::new(stored.as_str())?;
            let events = provider.fetch_events(transport, &account.id, ICS_CALENDAR_ID, range)?;
            Ok((events, None))
        }
        (
            ProviderKind::CalDav,
            ProviderConfig::CalDav {
                server_url,
                username,
            },
        ) => {
            let Some(password) = vault.load(&account.id)? else {
                return Err(CalendarError::AuthExpired);
            };
            let provider = CalDavProvider::new(
                server_url.clone(),
                username.clone(),
                password.as_str().to_owned(),
            )?;
            let calendars = provider.list_calendars(transport)?;
            let infos: Vec<CalendarInfo> = calendars
                .iter()
                .map(|calendar| calendar.info.clone())
                .collect();
            let mut events = Vec::new();
            for calendar in &calendars {
                let mut fetched =
                    provider.fetch_calendar_events(transport, &account.id, calendar, range)?;
                events.append(&mut fetched);
            }
            Ok((events, Some(infos)))
        }
        _ => Err(CalendarError::Storage(
            "account provider and configuration do not match".to_owned(),
        )),
    }
}

fn merge_calendar_prefs(
    account: &mut crate::settings::AccountSettings,
    calendars: &[CalendarInfo],
) {
    for calendar in calendars {
        if let Some(existing) = account
            .calendars
            .iter_mut()
            .find(|pref| pref.calendar_id == calendar.id)
        {
            existing.name = calendar.name.clone();
            if existing.color.is_none() {
                existing.color = calendar.color.clone();
            }
        } else if account.calendars.len() < 256 {
            account
                .calendars
                .push(CalendarPref::visible(calendar.clone()));
        }
    }
}

fn calendar_pref<'a>(
    settings: &'a AppSettings,
    account_id: &str,
    calendar_id: &str,
) -> Option<&'a CalendarPref> {
    settings
        .account(account_id)?
        .calendars
        .iter()
        .find(|pref| pref.calendar_id == calendar_id)
}

fn status_for_error(error: &CalendarError) -> crate::settings::AccountStatus {
    match error {
        CalendarError::AuthExpired => crate::settings::AccountStatus::SignInAgain {
            reason: Some("Sign-in expired".to_owned()),
        },
        CalendarError::AccessDenied(message) => crate::settings::AccountStatus::Error {
            message: truncate_message(message),
        },
        other => crate::settings::AccountStatus::Error {
            message: truncate_message(&other.to_string()),
        },
    }
}

fn truncate_message(text: &str) -> String {
    let mut output: String = text.chars().take(MAX_STORED_MESSAGE_CHARS).collect();
    if output.trim().is_empty() {
        output = "Sync failed".to_owned();
    }
    output
}

fn validate_label_text(label: &str) -> Result<String, CalendarError> {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
        return Err(CalendarError::Storage(
            "account label needs 1 to 64 characters".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Returns the default iCloud discovery URL for settings placeholders.
pub fn default_icloud_url() -> &'static str {
    ICLOUD_CALDAV_URL
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use crate::http::{HttpRequest, HttpResponse};
    use crate::settings::{AccountSettings, AccountStatus, AppSettings, MemoryVault};
    use std::cell::RefCell;

    struct Mock {
        responses: RefCell<Vec<HttpResponse>>,
        requests: RefCell<Vec<HttpRequest>>,
    }

    impl Mock {
        fn new(responses: Vec<HttpResponse>) -> Self {
            Self {
                responses: RefCell::new(responses),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for Mock {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
            self.requests.borrow_mut().push(request.clone());
            let mut responses = self.responses.borrow_mut();
            if responses.is_empty() {
                return Err(HttpError::Protocol("no mock response"));
            }
            Ok(responses.remove(0))
        }
    }

    fn range() -> TimeRange {
        TimeRange::new(
            "2026-12-16T00:00:00Z".parse().unwrap(),
            "2026-12-17T00:00:00Z".parse().unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn expired_account_keeps_ics_account_working() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let account = AccountSettings::caldav("Work", "https://dav.example.test/", "me").unwrap();
        let expired = account.id.clone();
        settings.add_account(account).unwrap();
        let ics = add_ics_account(
            &mut settings,
            &mut vault,
            "Family",
            "https://example.test/family.ics",
        )
        .unwrap();
        let now = "2026-12-16T10:00:00Z".parse::<Timestamp>().unwrap();
        let body = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:family\nSUMMARY:Dinner\nDTSTART:20261216T180000Z\nDURATION:PT1H\nEND:VEVENT\nEND:VCALENDAR\n";
        let mock = Mock::new(vec![HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }]);
        let report = sync_all(&mut settings, &mut vault, &mock, now, range());
        assert_eq!(report.events.len(), 1);
        assert_eq!(report.events[0].title, "Dinner");
        assert!(!report.accounts[0].ok);
        assert!(report.accounts[1].ok);
        assert!(matches!(
            settings.account(&expired).unwrap().status,
            AccountStatus::SignInAgain { .. }
        ));
        assert!(matches!(
            settings.account(&ics).unwrap().status,
            AccountStatus::Ready { last_sync: Some(_) }
        ));
    }

    #[test]
    fn hidden_and_home_excluded_calendars_are_respected() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let ids = add_ics_account(
            &mut settings,
            &mut vault,
            "Feed",
            "https://example.test/feed.ics",
        )
        .unwrap();
        set_calendar_prefs(
            &mut settings,
            &ids,
            ICS_CALENDAR_ID,
            "ICS feed",
            None,
            true,
            false,
        )
        .unwrap();
        let now = "2026-12-16T10:00:00Z".parse::<Timestamp>().unwrap();
        let body = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:one\nSUMMARY:Hidden\nDTSTART:20261216T100000Z\nDURATION:PT1H\nEND:VEVENT\nEND:VCALENDAR\n";
        let mock = Mock::new(vec![HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }]);
        let report = sync_all(&mut settings, &mut vault, &mock, now, range());
        assert!(report.events.is_empty());
        assert!(report.home_events.is_empty());
    }

    #[test]
    fn adding_caldav_checks_password_and_lists_calendars() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let response = HttpResponse {
            status: 207,
            headers: Vec::new(),
            body: b"<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/home/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar xmlns:c=\"urn:ietf:params:xml:ns:caldav\"/></d:resourcetype><d:displayname>Home</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>".to_vec(),
        };
        let mock = Mock::new(vec![
            HttpResponse { status: 207, headers: Vec::new(), body: b"<d:multistatus xmlns:d=\"DAV:\"><d:response><d:propstat><d:prop><d:current-user-principal><d:href>/principal/</d:href></d:current-user-principal></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>".to_vec() },
            HttpResponse { status: 207, headers: Vec::new(), body: b"<d:multistatus xmlns:d=\"DAV:\"><d:response><d:propstat><d:prop><d:calendar-home-set><d:href>/home/</d:href></d:calendar-home-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>".to_vec() },
            response,
        ]);
        let id = add_caldav_account(
            &mut settings,
            &mut vault,
            &mock,
            "iCloud",
            ICLOUD_CALDAV_URL,
            "user@example.test",
            "app-password",
        )
        .unwrap();
        assert_eq!(settings.account(&id).unwrap().calendars.len(), 1);
        assert_eq!(vault.load(&id).unwrap().unwrap().as_str(), "app-password");
        assert!(remove_account(&mut settings, &mut vault, &id));
        assert!(vault.load(&id).unwrap().is_none());
    }

    fn now() -> Timestamp {
        "2026-12-16T10:00:00Z".parse().unwrap()
    }

    #[test]
    fn sync_account_reports_a_missing_account() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let mock = Mock::new(Vec::new());
        assert!(matches!(
            sync_account(&mut settings, &mut vault, &mock, "missing", now(), range()),
            Err(CalendarError::Storage(_))
        ));
    }

    #[test]
    fn device_account_syncs_to_nothing() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let mock = Mock::new(Vec::new());
        let id = add_device_account(&mut settings, "Phone").unwrap();
        let events = sync_account(&mut settings, &mut vault, &mock, &id, now(), range()).unwrap();
        assert!(events.is_empty());
        assert!(matches!(
            settings.account(&id).unwrap().status,
            AccountStatus::Ready { last_sync: Some(_) }
        ));
    }

    #[test]
    fn ics_account_without_a_stored_link_fails() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let id = add_ics_account(
            &mut settings,
            &mut vault,
            "Feed",
            "https://example.test/f.ics",
        )
        .unwrap();
        vault.remove(&id).unwrap();
        let mock = Mock::new(Vec::new());
        assert!(matches!(
            sync_account(&mut settings, &mut vault, &mock, &id, now(), range()),
            Err(CalendarError::MissingSetting(_))
        ));
    }

    #[test]
    fn mismatched_provider_config_is_rejected() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let mut account = AccountSettings::ics("Feed").unwrap();
        account.provider = ProviderKind::Device;
        let id = account.id.clone();
        settings.accounts.push(account);
        let mock = Mock::new(Vec::new());
        assert!(matches!(
            sync_account(&mut settings, &mut vault, &mock, &id, now(), range()),
            Err(CalendarError::Storage(_))
        ));
    }

    #[test]
    fn caldav_account_without_password_needs_sign_in() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let account =
            AccountSettings::caldav("iCloud", ICLOUD_CALDAV_URL, "user@example.test").unwrap();
        let id = account.id.clone();
        settings.add_account(account).unwrap();
        let mock = Mock::new(Vec::new());
        assert!(matches!(
            sync_account(&mut settings, &mut vault, &mock, &id, now(), range()),
            Err(CalendarError::AuthExpired)
        ));
    }

    struct FailingVault;

    impl CredentialVault for FailingVault {
        fn store(
            &mut self,
            _account_id: &str,
            _secret: &SecretString,
        ) -> Result<(), CalendarError> {
            Err(CalendarError::Storage("vault is locked".to_owned()))
        }

        fn load(&self, _account_id: &str) -> Result<Option<SecretString>, CalendarError> {
            Ok(None)
        }

        fn remove(&mut self, _account_id: &str) -> Result<(), CalendarError> {
            Ok(())
        }
    }

    #[test]
    fn failed_vault_store_rolls_back_the_account() {
        let mut settings = AppSettings::default();
        let mut vault = FailingVault;
        assert!(
            add_ics_account(
                &mut settings,
                &mut vault,
                "Feed",
                "https://example.test/f.ics"
            )
            .is_err()
        );
        assert!(settings.accounts.is_empty());
    }

    #[test]
    fn add_ics_account_rejects_invalid_links_and_labels() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        assert!(add_ics_account(&mut settings, &mut vault, "Feed", "ftp://x").is_err());
        assert!(
            add_ics_account(&mut settings, &mut vault, "", "https://example.test/f.ics").is_err()
        );
        assert!(settings.accounts.is_empty());
    }

    #[test]
    fn set_calendar_prefs_requires_an_account() {
        let mut settings = AppSettings::default();
        assert!(
            set_calendar_prefs(&mut settings, "missing", "cal", "Name", None, false, true).is_err()
        );
    }

    #[test]
    fn provider_failures_are_stored_on_the_account() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let id = add_ics_account(
            &mut settings,
            &mut vault,
            "Feed",
            "https://example.test/f.ics",
        )
        .unwrap();
        let denied = Mock::new(vec![HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: Vec::new(),
        }]);
        assert!(matches!(
            sync_account(&mut settings, &mut vault, &denied, &id, now(), range()),
            Err(CalendarError::AccessDenied(_))
        ));
        assert!(matches!(
            settings.account(&id).unwrap().status,
            AccountStatus::Error { .. }
        ));
        let broken = Mock::new(vec![HttpResponse {
            status: 500,
            headers: Vec::new(),
            body: Vec::new(),
        }]);
        assert!(sync_account(&mut settings, &mut vault, &broken, &id, now(), range()).is_err());
        assert!(matches!(
            settings.account(&id).unwrap().status,
            AccountStatus::Error { .. }
        ));
    }

    #[test]
    fn truncate_message_bounds_and_fills_empty_text() {
        assert_eq!(truncate_message("ok"), "ok");
        assert_eq!(
            truncate_message(&"x".repeat(300)).len(),
            MAX_STORED_MESSAGE_CHARS
        );
        assert_eq!(truncate_message("   "), "Sync failed");
    }

    #[test]
    fn sync_all_skips_disabled_accounts() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let id = add_device_account(&mut settings, "Phone").unwrap();
        settings.account_mut(&id).unwrap().enabled = false;
        let report = sync_all(
            &mut settings,
            &mut vault,
            &Mock::new(Vec::new()),
            now(),
            range(),
        );
        assert!(report.accounts.is_empty());
        assert!(report.events.is_empty());
    }

    #[test]
    fn events_without_calendar_prefs_reach_home() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let account = AccountSettings::ics("Feed").unwrap();
        let id = account.id.clone();
        settings.add_account(account).unwrap();
        vault
            .store(
                &id,
                &SecretString::new("https://example.test/feed.ics".to_owned()),
            )
            .unwrap();
        let body = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:one\nSUMMARY:Visible\nDTSTART:20261216T100000Z\nDURATION:PT1H\nEND:VEVENT\nEND:VCALENDAR\n";
        let mock = Mock::new(vec![HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }]);
        let report = sync_all(&mut settings, &mut vault, &mock, now(), range());
        assert_eq!(report.events.len(), 1);
        assert_eq!(report.home_events.len(), 1);
        assert!(report.accounts[0].ok);
    }

    #[test]
    fn calendar_sync_updates_names_and_keeps_user_colour() {
        let mut account = AccountSettings::ics("Work").unwrap();
        account
            .set_calendar_prefs("cal-1", "Old", Some("#111111".to_owned()), false, true)
            .unwrap();
        let info = |id: &str, name: &str, color: Option<&str>| CalendarInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            color: color.map(str::to_owned),
        };
        merge_calendar_prefs(
            &mut account,
            &[
                info("cal-1", "New", Some("#222222")),
                info("cal-2", "Second", None),
            ],
        );
        let calendars = &account.calendars;
        assert_eq!(calendars.len(), 2);
        assert_eq!(calendars[0].name, "New");
        assert_eq!(calendars[0].color.as_deref(), Some("#111111"));
        assert_eq!(calendars[1].name, "Second");
        assert!(calendars[1].include_on_home);
    }

    #[test]
    fn caldav_account_checked_validates_the_label() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        assert!(
            add_caldav_account_checked(
                &mut settings,
                &mut vault,
                "",
                "https://example.test",
                "u",
                "p",
                &[]
            )
            .is_err()
        );
        assert!(settings.accounts.is_empty());
        assert_eq!(default_icloud_url(), ICLOUD_CALDAV_URL);
    }
}
