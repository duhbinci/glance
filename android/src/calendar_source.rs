//! Device calendar data from Android CalendarContract, with a portable fake for desktop previews.

use std::sync::{Arc, Mutex};

use glance_core::Timestamp;
use glance_core::calendar::{Account, Calendar, CalendarEvent, EventStatus, Provider, SignInState};
use jiff::ToSpan;
use jiff::tz::TimeZone;

use crate::coalesce::Coalescer;
use crate::sample;

/// Whether the phone's system calendars can be read in this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PermissionState {
    /// Android calendar permission has not been granted yet.
    #[default]
    Needed,
    /// Android calendar permission is denied.
    Denied,
    /// System calendars are readable (or sample data on desktop).
    Granted,
    /// Not running on Android or system provider unavailable.
    Unsupported,
    /// Desktop preview sample data.
    Sample,
}

impl PermissionState {
    /// Parse the bridge payload's permission key.
    pub fn parse(text: &str) -> Self {
        match text {
            "granted" => Self::Granted,
            "denied" => Self::Denied,
            "unsupported" => Self::Unsupported,
            "sample" => Self::Sample,
            _ => Self::Needed,
        }
    }

    /// True when the UI should offer the Allow calendar access action.
    pub fn needs_permission(self) -> bool {
        matches!(self, Self::Needed | Self::Denied)
    }
}

/// One snapshot of phone calendars and expanded events.
#[derive(Clone, Debug, Default)]
pub struct DeviceSnapshot {
    /// Permission state for this read.
    pub permission: PermissionState,
    /// Phone accounts, several per provider when present.
    pub accounts: Vec<Account>,
    /// Calendars belonging to those accounts.
    pub calendars: Vec<Calendar>,
    /// Expanded events in the near window.
    pub events: Vec<CalendarEvent>,
}

fn parse_color(text: &str) -> u32 {
    let trimmed = text.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        u32::from_str_radix(trimmed, 16).unwrap_or(0x25_63_eb)
    } else {
        0x25_63_eb
    }
}

fn provider_from_key(text: &str) -> Provider {
    match text.trim().to_ascii_lowercase().as_str() {
        "google" => Provider::Google,
        "icloud" => Provider::ICloud,
        "caldav" => Provider::CalDav,
        "ics" => Provider::Ics,
        _ => Provider::Phone,
    }
}

fn sign_in_from_key(text: &str) -> SignInState {
    match text.trim().to_ascii_lowercase().as_str() {
        "connected" => SignInState::Connected,
        "pending" => SignInState::Pending,
        _ => SignInState::NeedsSignIn,
    }
}

fn status_from_key(text: &str) -> EventStatus {
    match text.trim().to_ascii_lowercase().as_str() {
        "tentative" => EventStatus::Tentative,
        "cancelled" | "canceled" => EventStatus::Cancelled,
        "declined" => EventStatus::Declined,
        _ => EventStatus::Confirmed,
    }
}

/// Parses a JSON snapshot returned by the Kotlin CalendarBridge.
pub fn parse_snapshot(text: &str) -> DeviceSnapshot {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
        return DeviceSnapshot {
            permission: PermissionState::Unsupported,
            ..DeviceSnapshot::default()
        };
    };
    let permission = root
        .get("permission")
        .and_then(serde_json::Value::as_str)
        .map_or(PermissionState::Needed, PermissionState::parse);
    let accounts = root
        .get("accounts")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_owned();
                    let provider = item
                        .get("provider")
                        .and_then(serde_json::Value::as_str)
                        .map_or(Provider::Phone, provider_from_key);
                    let label = item
                        .get("label")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("Phone account")
                        .to_owned();
                    let detail = item
                        .get("detail")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let state = item
                        .get("state")
                        .and_then(serde_json::Value::as_str)
                        .map_or(SignInState::Connected, sign_in_from_key);
                    Some(Account {
                        id,
                        provider,
                        label,
                        detail,
                        state,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let calendars = root
        .get("calendars")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_owned();
                    let account_id = item.get("account_id")?.as_str()?.to_owned();
                    let name = item
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("Calendar")
                        .to_owned();
                    let color = item
                        .get("color")
                        .and_then(serde_json::Value::as_str)
                        .map_or(0x25_63_eb, parse_color);
                    Some(Calendar {
                        id,
                        account_id,
                        name,
                        color,
                        hidden: item
                            .get("hidden")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        show_in_next_meeting: item
                            .get("show_in_next_meeting")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(true),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let events = root
        .get("events")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let uid = item.get("uid")?.as_str()?.to_owned();
                    let account_id = item.get("account_id")?.as_str()?.to_owned();
                    let calendar_id = item.get("calendar_id")?.as_str()?.to_owned();
                    let title = item
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let start = Timestamp::from_second(item.get("start")?.as_i64()?).ok()?;
                    let end = Timestamp::from_second(item.get("end")?.as_i64()?).ok()?;
                    if end <= start {
                        return None;
                    }
                    Some(CalendarEvent {
                        uid,
                        account_id,
                        calendar_id,
                        title,
                        start,
                        end,
                        all_day: item
                            .get("all_day")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        location: item
                            .get("location")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        meeting_link: item
                            .get("meeting_link")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        status: item
                            .get("status")
                            .and_then(serde_json::Value::as_str)
                            .map_or(EventStatus::Confirmed, status_from_key),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    DeviceSnapshot {
        permission,
        accounts,
        calendars,
        events,
    }
}

#[cfg(target_os = "android")]
fn read_snapshot_json() -> Option<String> {
    let vm = jni::JavaVM::singleton().ok()?;
    vm.attach_current_thread(|env| -> jni::errors::Result<String> {
        let class = crate::android_bridge::calendar_bridge_class_for(env)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("readSnapshot"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[],
        )?;
        if value.is_null() {
            return Ok(String::new());
        }
        let object = value.l()?;
        let text = env.cast_local::<jni::objects::JString>(object)?;
        text.try_to_string(env)
    })
    .ok()
}

/// Opens Android's own Add account screen, optionally filtered to Google accounts.
pub fn open_add_account(google_only: bool) -> bool {
    #[cfg(target_os = "android")]
    {
        let Ok(vm) = jni::JavaVM::singleton() else {
            return false;
        };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
            let class = crate::android_bridge::calendar_bridge_class_for(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("openAddAccount"),
                jni::jni_sig!("(Z)V"),
                &[jni::JValue::Bool(if google_only {
                    jni::sys::JNI_TRUE
                } else {
                    jni::sys::JNI_FALSE
                })],
            )?;
            Ok(true)
        });
        result.unwrap_or(false)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = google_only;
        false
    }
}

/// Reads phone calendars and events. On desktop this returns sample data anchored to `now`.
pub fn read_device_snapshot(now: Timestamp, force_sample: bool) -> DeviceSnapshot {
    #[cfg(target_os = "android")]
    {
        if !force_sample {
            // The page and the account screen share the provider; never read it twice at once.
            static READING: Mutex<()> = Mutex::new(());
            let _reading = READING
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(json) = read_snapshot_json() {
                return parse_snapshot(&json);
            }
            return DeviceSnapshot {
                permission: PermissionState::Unsupported,
                ..DeviceSnapshot::default()
            };
        }
    }
    let _ = force_sample;
    if std::env::var("GLANCE_PREVIEW_STATE").is_ok_and(|states| states.contains("worst")) {
        return crate::worst::calendar(now);
    }
    sample_snapshot(now)
}

/// True when [`read_device_snapshot`] queries the phone and so must stay off the UI thread.
pub const fn reads_block() -> bool {
    cfg!(target_os = "android")
}

/// Reads snapshots on a worker thread and holds the newest one until the UI thread takes it.
///
/// One read runs at a time. Requests made while it runs collapse into one follow-up read, and
/// results are stored in the order the reads ran, so an older one never replaces a newer one.
pub struct SnapshotFetcher {
    ready: Arc<Mutex<Option<DeviceSnapshot>>>,
    worker: Coalescer<Timestamp>,
}

impl SnapshotFetcher {
    /// A fetcher for the phone's calendars (sample data on desktop).
    pub fn new() -> Self {
        Self::with_reader(|now| read_device_snapshot(now, false))
    }

    fn with_reader(read: impl Fn(Timestamp) -> DeviceSnapshot + Send + Sync + 'static) -> Self {
        let ready = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&ready);
        let worker = Coalescer::new("calendar-snapshot", move |now| {
            let snapshot = read(now);
            *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(snapshot);
        });
        Self { ready, worker }
    }

    /// Asks for a fresh read; the result is picked up later with [`Self::take`].
    pub fn request(&self, now: Timestamp) {
        if let Err(error) = self.worker.submit(now) {
            crate::logs::record("calendar", format!("Could not read calendars: {error}"));
        }
    }

    /// The newest finished read that has not been taken yet.
    pub fn take(&self) -> Option<DeviceSnapshot> {
        self.ready
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    /// True when no read is running or waiting.
    pub fn is_idle(&self) -> bool {
        self.worker.is_idle()
    }
}

impl Default for SnapshotFetcher {
    fn default() -> Self {
        Self::new()
    }
}

/// Builds a public sample calendar set anchored to `now` for previews and the desktop fake.
pub fn sample_snapshot(now: Timestamp) -> DeviceSnapshot {
    let time_zone = TimeZone::get(sample::HOME_ZONE).unwrap_or(TimeZone::UTC);
    let local_now = now.to_zoned_datetime(time_zone.clone());
    let today = local_now.date();
    let tomorrow = today.tomorrow().unwrap_or(today);
    let day_after = tomorrow.tomorrow().unwrap_or(tomorrow);
    let midnight = |date: jiff::civil::Date| {
        date.to_zoned_datetime(time_zone.clone())
            .map(|value| value.timestamp())
            .unwrap_or(now)
    };
    let plus = |seconds: i64| {
        Timestamp::from_second(now.as_second().saturating_add(seconds)).unwrap_or(now)
    };
    let event = |uid: &str,
                 account_id: &str,
                 calendar_id: &str,
                 title: &str,
                 start: Timestamp,
                 end: Timestamp,
                 location: &str,
                 link: &str| CalendarEvent {
        uid: uid.to_owned(),
        account_id: account_id.to_owned(),
        calendar_id: calendar_id.to_owned(),
        title: title.to_owned(),
        start,
        end,
        all_day: false,
        location: location.to_owned(),
        meeting_link: link.to_owned(),
        status: EventStatus::Confirmed,
    };
    let live_start = plus(-15 * 60);
    let live_end = plus(25 * 60);
    let next_start = local_now
        .checked_add(1_i32.hours())
        .map(|value| value.timestamp())
        .unwrap_or_else(|_| plus(3600));
    let next_end = local_now
        .checked_add(2_i32.hours())
        .map(|value| value.timestamp())
        .unwrap_or_else(|_| plus(7200));
    let tomorrow_start = midnight(tomorrow);
    let tomorrow_end = midnight(day_after);
    let day_after_ten =
        Timestamp::from_second(midnight(day_after).as_second().saturating_add(10 * 3600))
            .unwrap_or(now);
    let day_after_eleven =
        Timestamp::from_second(midnight(day_after).as_second().saturating_add(11 * 3600))
            .unwrap_or(now);
    let mut events = vec![
        event(
            "sample-design-review",
            "sample-work",
            "sample-work-main",
            "Design review",
            live_start,
            live_end,
            "Room 2",
            "https://meet.google.com/abc-defg-hij",
        ),
        // Same UID and start in the personal account: merged into one row.
        event(
            "sample-design-review",
            "sample-personal",
            "sample-personal-main",
            "Design review",
            live_start,
            live_end,
            "",
            "",
        ),
        event(
            "sample-team-sync",
            "sample-work",
            "sample-work-main",
            "Team sync",
            next_start,
            next_end,
            "https://meet.google.com/xyz-1234-567",
            "https://meet.google.com/xyz-1234-567",
        ),
        event(
            "sample-retro",
            "sample-work",
            "sample-work-main",
            "Sprint retrospective with the platform and design teams",
            day_after_ten,
            day_after_eleven,
            "",
            "",
        ),
    ];
    let mut holiday = event(
        "sample-holiday",
        "sample-personal",
        "sample-personal-holidays",
        "Public holiday",
        tomorrow_start,
        tomorrow_end,
        "",
        "",
    );
    holiday.all_day = true;
    events.push(holiday);
    DeviceSnapshot {
        permission: PermissionState::Sample,
        accounts: vec![
            Account {
                id: "sample-work".to_owned(),
                provider: Provider::Google,
                label: "Work".to_owned(),
                detail: "Google".to_owned(),
                state: SignInState::Connected,
            },
            Account {
                id: "sample-personal".to_owned(),
                provider: Provider::Google,
                label: "Personal".to_owned(),
                detail: "Google".to_owned(),
                state: SignInState::Connected,
            },
        ],
        calendars: vec![
            Calendar {
                id: "sample-work-main".to_owned(),
                account_id: "sample-work".to_owned(),
                name: "Work".to_owned(),
                color: 0x25_63_eb,
                hidden: false,
                show_in_next_meeting: true,
            },
            Calendar {
                id: "sample-personal-main".to_owned(),
                account_id: "sample-personal".to_owned(),
                name: "Personal".to_owned(),
                color: 0x16_a3_4a,
                hidden: false,
                show_in_next_meeting: true,
            },
            Calendar {
                id: "sample-personal-holidays".to_owned(),
                account_id: "sample-personal".to_owned(),
                name: "Holidays".to_owned(),
                color: 0xd9_77_06,
                hidden: false,
                show_in_next_meeting: true,
            },
        ],
        events,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_bridge_payload_and_filters_bad_values() {
        let payload = r##"{
            "permission":"granted",
            "accounts":[{"id":"a1","provider":"google","label":"Work","detail":"com.google","state":"connected"}],
            "calendars":[{"id":"c1","account_id":"a1","name":"Main","color":"#112233","hidden":false,"show_in_next_meeting":true}],
            "events":[
                {"uid":"u1","account_id":"a1","calendar_id":"c1","title":"Sync","start":1700000000,"end":1700003600,"all_day":false,"location":"Room","meeting_link":"https://meet.google.com/x","status":"tentative"},
                {"uid":"bad","account_id":"a1","calendar_id":"c1","title":"Bad","start":"no","end":1700003600},
                {"uid":"inverted","account_id":"a1","calendar_id":"c1","title":"Inverted","start":1700003600,"end":1700000000}
            ]
        }"##;
        let snapshot = parse_snapshot(payload);
        assert_eq!(snapshot.permission, PermissionState::Granted);
        assert_eq!(snapshot.accounts.len(), 1);
        assert_eq!(snapshot.accounts[0].provider, Provider::Google);
        assert_eq!(snapshot.calendars.len(), 1);
        assert_eq!(snapshot.calendars[0].color, 0x11_22_33);
        assert_eq!(snapshot.events.len(), 1);
        assert_eq!(snapshot.events[0].status, EventStatus::Tentative);
        assert_eq!(snapshot.events[0].location, "Room");
    }

    #[test]
    fn desktop_sample_has_two_accounts_live_and_all_day_events() {
        let now: Timestamp = "2026-12-16T12:09:00Z".parse().unwrap();
        let snapshot = sample_snapshot(now);
        assert_eq!(snapshot.permission, PermissionState::Sample);
        assert_eq!(snapshot.accounts.len(), 2);
        assert!(snapshot.events.iter().any(|event| event.all_day));
        assert!(
            snapshot
                .events
                .iter()
                .any(|event| event.start <= now && now < event.end)
        );
    }

    #[test]
    fn requests_during_a_read_become_one_follow_up_with_the_newest_result() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let wait = Duration::from_secs(5);
        let (started_tx, started) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let fetcher = SnapshotFetcher::with_reader(move |now: Timestamp| {
            started_tx.send(now.as_second()).unwrap();
            gate.lock().unwrap().recv_timeout(wait).unwrap();
            sample_snapshot(now)
        });
        let at = |second| Timestamp::from_second(second).unwrap();
        fetcher.request(at(1_000));
        assert_eq!(started.recv_timeout(wait).unwrap(), 1_000);
        fetcher.request(at(2_000));
        fetcher.request(at(3_000));
        assert!(fetcher.take().is_none());
        release.send(()).unwrap();
        assert_eq!(started.recv_timeout(wait).unwrap(), 3_000);
        release.send(()).unwrap();
        let deadline = Instant::now() + wait;
        while !fetcher.is_idle() {
            assert!(Instant::now() < deadline, "read did not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
        let newest = fetcher.take().unwrap();
        assert_eq!(
            newest.events[0].start,
            sample_snapshot(at(3_000)).events[0].start
        );
        assert!(fetcher.take().is_none());
        assert!(started.try_recv().is_err());
    }
}
