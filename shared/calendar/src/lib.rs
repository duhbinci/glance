//! Calendar accounts, providers, ICS parsing, recurrence expansion and sync.

pub mod caldav;
pub mod error;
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
    MemoryVault, ProviderConfig, SettingsView, calendar_name, migrate_ics_urls,
};
pub use sync::{
    AccountSyncResult, ICS_CALENDAR_ID, SyncReport, add_caldav_account, add_caldav_account_checked,
    add_device_account, add_ics_account, check_caldav_account, default_icloud_url, remove_account,
    set_calendar_prefs, sync_account, sync_all,
};
