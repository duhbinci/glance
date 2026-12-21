//! Calendar accounts, providers, ICS parsing, recurrence expansion and sync.

pub mod caldav;
pub mod error;
pub mod graph;
pub mod http;
pub mod ics;
pub mod ics_link;
pub mod model;
pub mod recurrence;
pub mod secret;
pub mod settings;
pub mod sync;

pub use caldav::{CalDavCalendar, CalDavCredentials, CalDavProvider, ICLOUD_CALDAV_URL};
pub use error::{CalendarError, HttpError};
pub use graph::{
    AuthCode, GraphProfile, MicrosoftConfig, OAuthTokens, Pkce, authorize_url, challenge_for,
    exchange_code, parse_redirect, refresh_tokens,
};
pub use http::{BlockingHttpClient, HttpRequest, HttpResponse, HttpTransport};
pub use ics::parse_ics;
pub use ics_link::IcsLinkProvider;
pub use model::{
    CalendarInfo, CalendarPref, Event, EventStatus, ProviderKind, TimeRange, TimeRangeError,
    merge_events,
};
pub use recurrence::{RecurrenceError, RecurrenceRule, Until, expand_dates, parse_rrule};
pub use secret::SecretString;
pub use settings::{
    AccountRow, AccountSettings, AccountStatus, AppSettings, CalendarRow, CredentialVault,
    DEFAULT_MICROSOFT_CLIENT_ID, DEFAULT_MICROSOFT_REDIRECT_URI, DEFAULT_MICROSOFT_TENANT,
    MemoryVault, ProviderConfig, SettingsView, migrate_ics_urls,
};
pub use sync::{
    AccountSyncResult, ICS_CALENDAR_ID, MicrosoftSignInStart, SyncReport, add_caldav_account,
    add_caldav_account_checked, add_device_account, add_ics_account, add_microsoft_account,
    begin_microsoft_sign_in, check_caldav_account, complete_microsoft_sign_in, default_icloud_url,
    remove_account, set_calendar_prefs, sync_account, sync_all,
};
