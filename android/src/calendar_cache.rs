//! Shared calendar state between the account screen, direct providers and the Calendar page.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use glance_calendar::{AppSettings, Event, EventStatus as ProviderStatus, ProviderKind};
use glance_core::calendar::{Account, Calendar, CalendarEvent, EventStatus, Provider, SignInState};

use crate::calendar_source::DeviceSnapshot;
use crate::coalesce::Coalescer;

const EVENTS_FILE: &str = "calendar-events.json";
const MAX_CACHE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
struct CacheData {
    events: Vec<Event>,
    settings: Option<AppSettings>,
    path: Option<PathBuf>,
    /// Bumped whenever the events get a newer source, so a slower disk load is dropped.
    generation: u64,
}

impl CacheData {
    /// Remembers where to save and returns the token a load from there must present.
    fn begin_load(&mut self, path: PathBuf) -> u64 {
        self.path = Some(path);
        self.generation += 1;
        self.generation
    }

    /// Takes loaded events unless a sync or another load started since `token` was issued.
    fn finish_load(&mut self, token: u64, events: Vec<Event>) -> bool {
        if token != self.generation || events.is_empty() {
            return false;
        }
        self.events = events;
        true
    }

    fn replace_events(&mut self, events: &[Event]) {
        self.events = events.to_vec();
        self.generation += 1;
    }
}

static CACHE: OnceLock<Mutex<CacheData>> = OnceLock::new();
static VERSION: AtomicU64 = AtomicU64::new(1);

fn cache() -> &'static Mutex<CacheData> {
    CACHE.get_or_init(|| Mutex::new(CacheData::default()))
}

fn lock() -> std::sync::MutexGuard<'static, CacheData> {
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn read_events(path: &Path) -> Vec<Event> {
    match std::fs::read(path) {
        Ok(bytes) if bytes.len() <= MAX_CACHE_BYTES => {
            serde_json::from_slice::<Vec<Event>>(&bytes).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

fn load(token: u64, path: &Path) {
    let events = read_events(path);
    if lock().finish_load(token, events) {
        VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

fn save((path, events): (PathBuf, Vec<Event>)) {
    if let Ok(json) = serde_json::to_vec(&events)
        && json.len() <= MAX_CACHE_BYTES
        && let Err(error) = crate::storage::write_atomic(&path, &String::from_utf8_lossy(&json))
    {
        crate::logs::record("calendar", format!("Could not save events: {error}"));
    }
}

/// The only writer of the events file, so saves land in order and the newest one wins.
fn saver() -> &'static Coalescer<(PathBuf, Vec<Event>)> {
    static SAVER: OnceLock<Coalescer<(PathBuf, Vec<Event>)>> = OnceLock::new();
    SAVER.get_or_init(|| Coalescer::new("calendar-save", save))
}

/// Starts loading cached direct-provider events from the app data folder on a worker thread and
/// remembers where to save them. [`version`] changes once the events arrive.
pub fn init(data_dir: &Path) {
    let path = data_dir.join(EVENTS_FILE);
    let token = lock().begin_load(path.clone());
    if let Err(error) = std::thread::Builder::new()
        .name("calendar-load".to_owned())
        .spawn(move || load(token, &path))
    {
        crate::logs::record("calendar", format!("Could not load saved events: {error}"));
    }
}

/// Like [`init`], but loads before returning, for one-off renders that never redraw.
pub fn init_blocking(data_dir: &Path) {
    let path = data_dir.join(EVENTS_FILE);
    let token = lock().begin_load(path.clone());
    load(token, &path);
}

/// Stores the latest synced direct-provider events and settings-derived calendar preferences.
/// The file is written on a worker thread.
pub fn set_events(events: &[Event], settings: &AppSettings) {
    let mut data = lock();
    data.replace_events(events);
    data.settings = Some(settings.clone());
    // Queued under the lock so that saves keep the order of the updates.
    if let Some(path) = data.path.clone()
        && let Err(error) = saver().submit((path, data.events.clone()))
    {
        crate::logs::record("calendar", format!("Could not save events: {error}"));
    }
    VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Refreshes calendar preferences whenever the account screen changes settings.
pub fn update_settings(settings: &AppSettings) {
    let mut data = lock();
    data.settings = Some(settings.clone());
    VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Marks a one-shot refresh after the account screen closes or a phone account is added.
pub fn request_refresh() {
    VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Current cache version, used to detect account-screen changes cheaply.
pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

fn hex_to_u32(text: &str) -> Option<u32> {
    let trimmed = text.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        u32::from_str_radix(trimmed, 16).ok()
    } else {
        None
    }
}

fn provider_for_kind(kind: ProviderKind) -> Provider {
    match kind {
        ProviderKind::Device => Provider::Phone,
        ProviderKind::Microsoft => Provider::Microsoft,
        ProviderKind::CalDav => Provider::ICloud,
        ProviderKind::Ics => Provider::Ics,
    }
}

fn default_color(kind: ProviderKind) -> u32 {
    match kind {
        ProviderKind::Device => 0x25_63_eb,
        ProviderKind::Microsoft => 0x0f_6c_bd,
        ProviderKind::CalDav => 0x16_a3_4a,
        ProviderKind::Ics => 0xd9_77_06,
    }
}

fn convert_event(event: &Event) -> CalendarEvent {
    let account_id = event.account_id.clone();
    CalendarEvent {
        uid: event.uid.clone(),
        account_id: account_id.clone(),
        calendar_id: format!("{account_id}::{}", event.calendar_id),
        title: event.title.clone(),
        start: event.start,
        end: event.end,
        all_day: event.all_day,
        location: event.location.clone().unwrap_or_default(),
        meeting_link: event.meeting_link.clone().unwrap_or_default(),
        status: match event.status {
            ProviderStatus::Accepted => EventStatus::Confirmed,
            ProviderStatus::Tentative => EventStatus::Tentative,
            ProviderStatus::Declined => EventStatus::Declined,
            ProviderStatus::Cancelled => EventStatus::Cancelled,
        },
    }
}

/// Overlays direct-provider accounts/events and saved calendar preferences onto a device snapshot.
pub fn merge_into(snapshot: &mut DeviceSnapshot) {
    let data = lock();
    merge_snapshot(snapshot, &data);
}

fn merge_snapshot(snapshot: &mut DeviceSnapshot, data: &CacheData) {
    let mut calendars: Vec<Calendar> = snapshot.calendars.clone();
    if let Some(settings) = &data.settings {
        // Saved preferences also control phone accounts discovered through CalendarContract.
        for account in &settings.accounts {
            for pref in &account.calendars {
                // Phone account ids are hashed in settings but raw in the bridge snapshot;
                // CalendarContract calendar ids are unique, so device rows match by id.
                let target = if account.provider == ProviderKind::Device {
                    calendars
                        .iter_mut()
                        .find(|calendar| calendar.id == pref.calendar_id)
                } else {
                    calendars.iter_mut().find(|calendar| {
                        calendar.account_id == account.id && calendar.id == pref.calendar_id
                    })
                };
                if let Some(calendar) = target {
                    if let Some(color) = pref.color.as_deref().and_then(hex_to_u32) {
                        calendar.color = color;
                    }
                    calendar.hidden = pref.hidden;
                    calendar.show_in_next_meeting = pref.include_on_home;
                }
            }
            if account.provider == ProviderKind::Device {
                if let Some(account_row) = snapshot
                    .accounts
                    .iter_mut()
                    .find(|row| row.id == account.id)
                {
                    if account_row.label != account.label && !account.label.is_empty() {
                        account_row.label = account.label.clone();
                    }
                    if account.status.needs_sign_in() {
                        account_row.state = SignInState::NeedsSignIn;
                    }
                }
                continue;
            }
            let provider = provider_for_kind(account.provider);
            if !snapshot.accounts.iter().any(|row| row.id == account.id) {
                snapshot.accounts.push(Account {
                    id: account.id.clone(),
                    provider,
                    label: account.label.clone(),
                    detail: account.status.summary(),
                    state: if account.status.needs_sign_in() {
                        SignInState::NeedsSignIn
                    } else {
                        SignInState::Connected
                    },
                });
            }
            for pref in &account.calendars {
                let id = format!("{}::{}", account.id, pref.calendar_id);
                let color = pref
                    .color
                    .as_deref()
                    .and_then(hex_to_u32)
                    .unwrap_or_else(|| default_color(account.provider));
                if let Some(existing) = calendars.iter_mut().find(|row| row.id == id) {
                    existing.name = pref.name.clone();
                    existing.color = color;
                    existing.hidden = pref.hidden;
                    existing.show_in_next_meeting = pref.include_on_home;
                } else {
                    calendars.push(Calendar {
                        id,
                        account_id: account.id.clone(),
                        name: pref.name.clone(),
                        color,
                        hidden: pref.hidden,
                        show_in_next_meeting: pref.include_on_home,
                    });
                }
            }
        }
    }
    let mut events = snapshot.events.clone();
    for event in &data.events {
        // Drop cached events whose account was removed from settings.
        if let Some(settings) = &data.settings
            && settings.account(&event.account_id).is_none()
        {
            continue;
        }
        let converted = convert_event(event);
        // Ensure an event from an account whose prefs were never saved is still visible.
        if !calendars.iter().any(|row| row.id == converted.calendar_id)
            && let Some(settings) = &data.settings
            && let Some(account) = settings.account(&converted.account_id)
        {
            calendars.push(Calendar {
                id: converted.calendar_id.clone(),
                account_id: account.id.clone(),
                name: "Calendar".to_owned(),
                color: default_color(account.provider),
                hidden: false,
                show_in_next_meeting: true,
            });
        }
        events.push(converted);
    }
    snapshot.accounts.sort_by(|a, b| a.label.cmp(&b.label));
    snapshot.calendars = calendars;
    snapshot.events = events;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_calendar::{AccountSettings, AccountStatus};
    use glance_core::Timestamp;
    use glance_core::calendar::{CalendarModel, next_meeting};

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn now() -> Timestamp {
        at("2026-12-16T12:09:00Z")
    }

    fn data_with(settings: AppSettings, events: Vec<Event>) -> CacheData {
        CacheData {
            events,
            settings: Some(settings),
            path: None,
            generation: 0,
        }
    }

    fn provider_event(
        account_id: &str,
        calendar_id: &str,
        uid: &str,
        title: &str,
        start: &str,
        end: &str,
    ) -> Event {
        Event {
            uid: uid.to_owned(),
            account_id: account_id.to_owned(),
            calendar_id: calendar_id.to_owned(),
            title: title.to_owned(),
            start: at(start),
            end: at(end),
            all_day: false,
            location: None,
            meeting_link: None,
            status: ProviderStatus::Accepted,
        }
    }

    fn device_event(
        uid: &str,
        calendar_id: &str,
        title: &str,
        start: &str,
        end: &str,
    ) -> CalendarEvent {
        CalendarEvent {
            uid: uid.to_owned(),
            account_id: "phone:one".to_owned(),
            calendar_id: calendar_id.to_owned(),
            title: title.to_owned(),
            start: at(start),
            end: at(end),
            all_day: false,
            location: "Room 1".to_owned(),
            meeting_link: String::new(),
            status: EventStatus::Confirmed,
        }
    }

    #[test]
    fn cache_applies_hidden_and_color_preferences_to_device_calendar() {
        let mut device = DeviceSnapshot {
            permission: crate::calendar_source::PermissionState::Granted,
            accounts: vec![Account {
                id: "phone:com.google:a@example.test".to_owned(),
                provider: Provider::Google,
                label: "A".to_owned(),
                detail: "com.google".to_owned(),
                state: SignInState::Connected,
            }],
            calendars: vec![Calendar {
                id: "42".to_owned(),
                account_id: "phone:com.google:a@example.test".to_owned(),
                name: "Main".to_owned(),
                color: 0x11_22_33,
                hidden: false,
                show_in_next_meeting: true,
            }],
            events: Vec::new(),
        };
        let mut account = AccountSettings::device("A").unwrap();
        account
            .set_calendar_prefs("42", "Main", Some("#334455".to_owned()), true, false)
            .unwrap();
        let mut settings = AppSettings::default();
        let account_id = account.id.clone();
        settings.add_account(account).unwrap();
        // Settings hashes phone account ids while the bridge keeps the raw id.
        assert_ne!(device.calendars[0].account_id, account_id);
        merge_snapshot(&mut device, &data_with(settings, Vec::new()));
        assert_eq!(device.calendars.len(), 1);
        assert_eq!(device.calendars[0].color, 0x33_44_55);
        assert!(device.calendars[0].hidden);
        assert!(!device.calendars[0].show_in_next_meeting);
    }

    #[test]
    fn direct_provider_events_and_colours_reach_calendar_and_home() {
        let mut account = AccountSettings::microsoft("Work", None).unwrap();
        account
            .set_calendar_prefs("cal-1", "Work", Some("#112233".to_owned()), false, true)
            .unwrap();
        let account_id = account.id.clone();
        let mut settings = AppSettings::default();
        settings.add_account(account).unwrap();
        let data = data_with(
            settings,
            vec![provider_event(
                &account_id,
                "cal-1",
                "planning",
                "Planning",
                "2026-12-16T13:00:00Z",
                "2026-12-16T14:00:00Z",
            )],
        );
        let mut snapshot = DeviceSnapshot::default();
        merge_snapshot(&mut snapshot, &data);

        assert_eq!(snapshot.accounts.len(), 1);
        assert_eq!(snapshot.accounts[0].provider, Provider::Microsoft);
        assert_eq!(snapshot.accounts[0].state, SignInState::Connected);
        assert_eq!(snapshot.calendars.len(), 1);
        assert_eq!(snapshot.calendars[0].name, "Work");
        assert_eq!(snapshot.calendars[0].color, 0x11_22_33);

        let model =
            CalendarModel::build(now(), "UTC", &snapshot.calendars, &snapshot.events).unwrap();
        let hero = model.hero.unwrap();
        assert_eq!(hero.title, "Planning");
        assert_eq!(hero.color, 0x11_22_33);
        let home = next_meeting(now(), "UTC", &snapshot.calendars, &snapshot.events)
            .unwrap()
            .unwrap();
        assert_eq!(home.title, "Planning");
        assert_eq!(home.color, 0x11_22_33);
    }

    #[test]
    fn hidden_direct_calendar_is_left_out_of_both_pages() {
        let mut account =
            AccountSettings::caldav("iCloud", "https://caldav.example.test/", "me@example.test")
                .unwrap();
        account
            .set_calendar_prefs("hidden", "Hidden", Some("#445566".to_owned()), true, true)
            .unwrap();
        account
            .set_calendar_prefs("shown", "Shown", Some("#778899".to_owned()), false, true)
            .unwrap();
        let account_id = account.id.clone();
        let mut settings = AppSettings::default();
        settings.add_account(account).unwrap();
        let data = data_with(
            settings,
            vec![
                provider_event(
                    &account_id,
                    "hidden",
                    "secret",
                    "Secret",
                    "2026-12-16T13:00:00Z",
                    "2026-12-16T14:00:00Z",
                ),
                provider_event(
                    &account_id,
                    "shown",
                    "visible",
                    "Visible",
                    "2026-12-16T14:00:00Z",
                    "2026-12-16T15:00:00Z",
                ),
            ],
        );
        let mut snapshot = DeviceSnapshot::default();
        merge_snapshot(&mut snapshot, &data);

        let model =
            CalendarModel::build(now(), "UTC", &snapshot.calendars, &snapshot.events).unwrap();
        assert!(model.agenda.iter().all(|row| row.title != "Secret"));
        assert_eq!(model.hero.unwrap().title, "Visible");
        let home = next_meeting(now(), "UTC", &snapshot.calendars, &snapshot.events)
            .unwrap()
            .unwrap();
        assert_eq!(home.title, "Visible");
    }

    #[test]
    fn duplicate_meeting_from_device_and_direct_provider_is_shown_once() {
        let account = AccountSettings::ics("Holidays").unwrap();
        let account_id = account.id.clone();
        let mut settings = AppSettings::default();
        settings.add_account(account).unwrap();
        let mut snapshot = DeviceSnapshot {
            permission: crate::calendar_source::PermissionState::Granted,
            accounts: vec![Account {
                id: "phone:one".to_owned(),
                provider: Provider::Google,
                label: "Phone".to_owned(),
                detail: String::new(),
                state: SignInState::Connected,
            }],
            calendars: vec![Calendar {
                id: "42".to_owned(),
                account_id: "phone:one".to_owned(),
                name: "Phone".to_owned(),
                color: 0x11_11_11,
                hidden: false,
                show_in_next_meeting: true,
            }],
            events: vec![device_event(
                "dup",
                "42",
                "Shared meeting",
                "2026-12-16T13:00:00Z",
                "2026-12-16T14:00:00Z",
            )],
        };
        let data = data_with(
            settings,
            vec![provider_event(
                &account_id,
                "ics-1",
                "dup",
                "",
                "2026-12-16T13:00:00Z",
                "2026-12-16T14:00:00Z",
            )],
        );
        merge_snapshot(&mut snapshot, &data);
        assert_eq!(snapshot.events.len(), 2);

        let model =
            CalendarModel::build(now(), "UTC", &snapshot.calendars, &snapshot.events).unwrap();
        assert_eq!(model.total_agenda_rows, 1);
        assert_eq!(model.hero.unwrap().title, "Shared meeting");
    }

    #[test]
    fn expired_direct_account_needs_sign_in_and_gets_a_default_colour() {
        let mut account = AccountSettings::ics("Holidays").unwrap();
        account.status = AccountStatus::SignInAgain {
            reason: Some("token expired".to_owned()),
        };
        let account_id = account.id.clone();
        let mut settings = AppSettings::default();
        settings.add_account(account).unwrap();
        let data = data_with(
            settings,
            vec![provider_event(
                &account_id,
                "ics-cal",
                "holiday",
                "Holiday",
                "2026-12-16T13:00:00Z",
                "2026-12-16T14:00:00Z",
            )],
        );
        let mut snapshot = DeviceSnapshot::default();
        merge_snapshot(&mut snapshot, &data);

        assert_eq!(snapshot.accounts[0].provider, Provider::Ics);
        assert_eq!(snapshot.accounts[0].state, SignInState::NeedsSignIn);
        assert_eq!(snapshot.calendars[0].color, 0xd9_77_06);
        assert!(snapshot.calendars[0].show_in_next_meeting);
    }

    #[test]
    fn cached_events_from_removed_accounts_are_dropped() {
        let stale = provider_event(
            "gone-account",
            "cal-1",
            "stale",
            "Stale",
            "2026-12-16T13:00:00Z",
            "2026-12-16T14:00:00Z",
        );
        let mut snapshot = DeviceSnapshot::default();
        merge_snapshot(
            &mut snapshot,
            &data_with(AppSettings::default(), vec![stale.clone()]),
        );
        assert!(snapshot.events.is_empty());
        assert!(snapshot.calendars.is_empty());

        // Before settings load, cached events stay usable.
        let mut early = DeviceSnapshot::default();
        merge_snapshot(
            &mut early,
            &CacheData {
                events: vec![stale],
                settings: None,
                path: None,
                generation: 0,
            },
        );
        assert_eq!(early.events.len(), 1);
    }

    #[test]
    fn a_late_load_never_replaces_newer_events() {
        let event = |uid: &str| {
            provider_event(
                "a",
                "c",
                uid,
                uid,
                "2026-12-16T13:00:00Z",
                "2026-12-16T14:00:00Z",
            )
        };
        let mut data = CacheData::default();
        let token = data.begin_load(PathBuf::from("events"));
        data.replace_events(&[event("synced")]);
        assert!(!data.finish_load(token, vec![event("disk")]));
        assert_eq!(data.events[0].uid, "synced");

        // A sync that returned nothing is newer than the file too.
        let token = data.begin_load(PathBuf::from("events"));
        data.replace_events(&[]);
        assert!(!data.finish_load(token, vec![event("disk")]));
        assert!(data.events.is_empty());

        let older = data.begin_load(PathBuf::from("old"));
        let newer = data.begin_load(PathBuf::from("new"));
        assert!(data.finish_load(newer, vec![event("new")]));
        assert!(!data.finish_load(older, vec![event("old")]));
        assert_eq!(data.events[0].uid, "new");
    }
}
