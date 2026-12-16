//! Shared calendar state between the account screen, direct providers and the Calendar page.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use glance_calendar::{AppSettings, Event, EventStatus as ProviderStatus, ProviderKind};
use glance_core::calendar::{Account, Calendar, CalendarEvent, EventStatus, Provider, SignInState};

use crate::calendar_source::DeviceSnapshot;

const EVENTS_FILE: &str = "calendar-events.json";
const MAX_CACHE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
struct CacheData {
    events: Vec<Event>,
    settings: Option<AppSettings>,
    path: Option<PathBuf>,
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

/// Loads cached direct-provider events from the app data folder and remembers where to save them.
pub fn init(data_dir: &Path) {
    let path = data_dir.join(EVENTS_FILE);
    let loaded = match std::fs::read(&path) {
        Ok(bytes) if bytes.len() <= MAX_CACHE_BYTES => {
            serde_json::from_slice::<Vec<Event>>(&bytes).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let mut data = lock();
    data.path = Some(path);
    if !loaded.is_empty() {
        data.events = loaded;
    }
    VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Stores the latest synced direct-provider events and settings-derived calendar preferences.
pub fn set_events(events: &[Event], settings: &AppSettings) {
    let mut data = lock();
    data.events = events.to_vec();
    data.settings = Some(settings.clone());
    if let Some(path) = data.path.clone()
        && let Ok(json) = serde_json::to_vec(&data.events)
        && json.len() <= MAX_CACHE_BYTES
    {
        let _ = crate::storage::write_atomic(&path, &String::from_utf8_lossy(&json));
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
    let mut calendars: Vec<Calendar> = snapshot.calendars.clone();
    if let Some(settings) = &data.settings {
        // Saved preferences also control phone accounts discovered through CalendarContract.
        for account in &settings.accounts {
            for pref in &account.calendars {
                if let Some(calendar) = calendars.iter_mut().find(|calendar| {
                    calendar.account_id == account.id && calendar.id == pref.calendar_id
                }) {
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
    use glance_calendar::{AccountSettings, CalendarPref, Event};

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
        device.accounts[0].id = account_id.clone();
        device.calendars[0].account_id = account_id;
        update_settings(&settings);
        merge_into(&mut device);
        assert_eq!(device.calendars.len(), 1);
        assert_eq!(device.calendars[0].color, 0x33_44_55);
        assert!(device.calendars[0].hidden);
        assert!(!device.calendars[0].show_in_next_meeting);
        let _ = CalendarPref::visible(glance_calendar::CalendarInfo {
            id: "x".to_owned(),
            name: "X".to_owned(),
            color: None,
        });
        let _ = Event::is_visible;
    }
}
