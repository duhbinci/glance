//! Calendar page runtime: refreshes phone calendars and applies the core page model to Slint.

use std::cell::RefCell;

use glance_core::Timestamp;
use glance_core::calendar::CalendarModel;
use slint::{Color, ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::calendar_cache;
use crate::calendar_source::{self, DeviceSnapshot, PermissionState};
use crate::sample;
use crate::ui::AgendaRow;

const PERMISSION_WAIT_SECONDS: i64 = 30;
const PERMISSION_RECHECK_SECONDS: i64 = 5;

fn to_color(rgb: u32) -> Color {
    Color::from_rgb_u8(
        ((rgb >> 16) & 0xff) as u8,
        ((rgb >> 8) & 0xff) as u8,
        (rgb & 0xff) as u8,
    )
}

fn split_hero_time(text: &str) -> (String, String) {
    if let Some((main, suffix)) = text.rsplit_once(' ') {
        (main.to_owned(), suffix.to_owned())
    } else {
        (text.to_owned(), String::new())
    }
}

fn empty_model() -> CalendarModel {
    CalendarModel {
        hero: None,
        agenda: Vec::new(),
        more_count: 0,
        total_agenda_rows: 0,
    }
}

struct Inner {
    snapshot: DeviceSnapshot,
    last_device_sync_sec: i64,
    permission_wait_until: Option<i64>,
    last_cache_version: u64,
}

/// Owns the cached phone-calendar snapshot and refreshes it without blocking the UI thread.
pub struct CalendarRuntime {
    inner: RefCell<Inner>,
}

impl CalendarRuntime {
    /// Reads the initial device snapshot (sample data on desktop) and remembers the current cache.
    pub fn new(now: Timestamp) -> Self {
        let snapshot = calendar_source::read_device_snapshot(now, false);
        Self {
            inner: RefCell::new(Inner {
                snapshot,
                last_device_sync_sec: now.as_second(),
                permission_wait_until: None,
                last_cache_version: calendar_cache::version(),
            }),
        }
    }

    /// Re-reads phone calendars on demand and marks the UI for a refresh.
    pub fn refresh_device(&self, now: Timestamp) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.snapshot = calendar_source::read_device_snapshot(now, false);
            inner.last_device_sync_sec = now.as_second();
            inner.last_cache_version = calendar_cache::version();
        }
        calendar_cache::request_refresh();
    }

    /// Requests Android's calendar permission and starts polling the snapshot for the answer.
    pub fn request_permission(&self, now: Timestamp) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.permission_wait_until = Some(now.as_second() + PERMISSION_WAIT_SECONDS);
        }
        #[cfg(target_os = "android")]
        {
            crate::permissions::request_permission(
                crate::permissions::Permission::CalendarRead,
                |_outcome| {
                    calendar_cache::request_refresh();
                },
            );
        }
        let _ = now;
    }

    /// Periodic check from the live ticker. Returns true when the page should be redrawn.
    pub fn poll(&self, now: Timestamp, active: bool, refresh_seconds: i64) -> bool {
        let now_sec = now.as_second();
        let cache_version = calendar_cache::version();
        let mut changed = false;
        let Ok(mut inner) = self.inner.try_borrow_mut() else {
            return false;
        };
        if inner.last_cache_version != cache_version {
            inner.last_cache_version = cache_version;
            changed = true;
        }
        let waiting_permission = inner
            .permission_wait_until
            .is_some_and(|until| now_sec <= until);
        let permission_needed = inner.snapshot.permission.needs_permission();
        let sample = inner.snapshot.permission == PermissionState::Sample;
        if waiting_permission {
            let previous = inner.snapshot.permission;
            inner.snapshot = calendar_source::read_device_snapshot(now, false);
            inner.last_device_sync_sec = now_sec;
            if inner.snapshot.permission != previous {
                changed = true;
            }
            if !inner.snapshot.permission.needs_permission() {
                inner.permission_wait_until = None;
                changed = true;
            }
        } else if inner.permission_wait_until.is_some() {
            inner.permission_wait_until = None;
            changed = true;
        }
        if active && !sample {
            let due = now_sec.saturating_sub(inner.last_device_sync_sec) >= refresh_seconds;
            let permission_changed = permission_needed
                && now_sec.saturating_sub(inner.last_device_sync_sec) >= PERMISSION_RECHECK_SECONDS;
            if due || permission_changed {
                let previous = inner.snapshot.permission;
                inner.snapshot = calendar_source::read_device_snapshot(now, false);
                inner.last_device_sync_sec = now_sec;
                // Events change between reads even when the permission does not, so repaint.
                if due || inner.snapshot.permission != previous {
                    changed = true;
                }
            }
        }
        changed
    }

    /// Builds the core calendar model from device calendars, direct providers and preferences.
    pub fn model(&self, now: Timestamp) -> (CalendarModel, PermissionState) {
        let Ok(inner) = self.inner.try_borrow() else {
            return (empty_model(), PermissionState::Unsupported);
        };
        let permission = inner.snapshot.permission;
        let mut merged = inner.snapshot.clone();
        calendar_cache::merge_into(&mut merged);
        let model = CalendarModel::build(now, sample::HOME_ZONE, &merged.calendars, &merged.events)
            .unwrap_or_else(|_| empty_model());
        (model, permission)
    }

    /// Applies the Calendar page model and Home next-meeting summary to Slint.
    pub fn apply_to_ui(&self, ui: &GlanceApp, now: Timestamp) {
        let (model, permission) = self.model(now);
        ui.set_calendar_permission_needed(permission.needs_permission());
        ui.set_calendar_phase(SharedString::from(
            glance_core::clock::ClockModel::from_instant(
                now,
                sample::HOME_ZONE,
                glance_core::clock::ClockOptions::default(),
            )
            .map_or_else(|_| "day".to_owned(), |clock| clock.phase),
        ));
        if let Some(hero) = &model.hero {
            let (time, ampm) = split_hero_time(&hero.time);
            ui.set_calendar_hero_kind(SharedString::from(if hero.live { "now" } else { "next" }));
            ui.set_calendar_hero_time(SharedString::from(time));
            ui.set_calendar_hero_ampm(SharedString::from(ampm));
            ui.set_calendar_hero_title(SharedString::from(hero.title.as_str()));
            ui.set_calendar_hero_detail(SharedString::from(hero.detail.as_str()));
            ui.set_calendar_hero_location(SharedString::from(hero.location.as_str()));
            ui.set_calendar_hero_calendar(SharedString::from(hero.calendar_name.as_str()));
            ui.set_calendar_hero_color(to_color(hero.color));
        } else {
            ui.set_calendar_hero_kind(SharedString::from("none"));
            ui.set_calendar_hero_time(SharedString::from(""));
            ui.set_calendar_hero_ampm(SharedString::from(""));
            ui.set_calendar_hero_title(SharedString::from(""));
            ui.set_calendar_hero_detail(SharedString::from(""));
            ui.set_calendar_hero_location(SharedString::from(""));
            ui.set_calendar_hero_calendar(SharedString::from(""));
            ui.set_calendar_hero_color(Color::from_rgb_u8(0xc3, 0x26, 0x2e));
        }
        let rows: Vec<AgendaRow> = model
            .agenda
            .iter()
            .map(|row| AgendaRow {
                day_offset: row.day_offset,
                day_label: SharedString::from(row.day_label.as_str()),
                time: SharedString::from(row.time.as_str()),
                title: SharedString::from(row.title.as_str()),
                subtitle: SharedString::from(row.subtitle.as_str()),
                live: row.live,
                color: to_color(row.color),
                uid: SharedString::from(row.uid.as_str()),
            })
            .collect();
        ui.set_calendar_agenda(ModelRc::new(VecModel::from(rows)));
        ui.set_calendar_agenda_total(i32::try_from(model.total_agenda_rows).unwrap_or(i32::MAX));
        ui.set_calendar_agenda_more(i32::try_from(model.more_count).unwrap_or(i32::MAX));

        let mut merged = {
            let Ok(inner) = self.inner.try_borrow() else {
                return;
            };
            inner.snapshot.clone()
        };
        calendar_cache::merge_into(&mut merged);
        let home = glance_core::calendar::next_meeting(
            now,
            sample::HOME_ZONE,
            &merged.calendars,
            &merged.events,
        )
        .ok()
        .flatten();
        match home {
            Some(meeting) => {
                ui.set_home_next_title(SharedString::from(meeting.title.as_str()));
                ui.set_home_next_line(SharedString::from(meeting.line.as_str()));
                ui.set_home_next_live(meeting.live);
            }
            None => {
                ui.set_home_next_title(SharedString::from("No upcoming meetings"));
                ui.set_home_next_line(SharedString::from(""));
                ui.set_home_next_live(false);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn hero_time_splits_meridiem() {
        assert_eq!(
            split_hero_time("09:30 AM"),
            ("09:30".to_owned(), "AM".to_owned())
        );
        assert_eq!(
            split_hero_time("17:00"),
            ("17:00".to_owned(), String::new())
        );
    }

    #[test]
    fn model_builds_sample_hero_and_agenda() {
        let now: Timestamp = "2026-12-16T12:09:00Z".parse().unwrap();
        let runtime = CalendarRuntime::new(now);
        let (model, permission) = runtime.model(now);
        assert_eq!(permission, PermissionState::Sample);
        let hero = model.hero.unwrap();
        assert!(hero.live);
        assert_eq!(hero.title, "Design review");
        assert!(model.agenda.len() >= 2);
    }

    #[test]
    fn runtime_polls_refreshes_and_applies_the_sample_calendar() {
        let ui = crate::test_platform::test_ui();
        let now: Timestamp = "2026-12-16T12:09:00Z".parse().unwrap();
        let runtime = CalendarRuntime::new(now);

        runtime.request_permission(now);
        assert!(
            runtime.poll(now, false, 60),
            "the sample snapshot ends the permission wait"
        );

        runtime.refresh_device(now);
        let later = Timestamp::from_second(now.as_second() + 61).unwrap();
        let _ = runtime.poll(later, true, 60);

        runtime.apply_to_ui(&ui, now);
        assert!(!ui.get_calendar_permission_needed());
        assert_eq!(ui.get_calendar_hero_kind().as_str(), "now");
        assert_eq!(ui.get_calendar_hero_title().as_str(), "Design review");
        assert!(ui.get_calendar_agenda().row_count() >= 2);
        assert_eq!(ui.get_home_next_title().as_str(), "Design review");
    }
}
