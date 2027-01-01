//! Generic AI usage model and the tracker that decides which providers the page features.
//!
//! Pure logic: everything is driven by the observations and `now` passed in.
//! A new provider needs a [`ProviderId`] entry (name and accent) and one conversion
//! function that builds a [`UsageProvider`].

use std::collections::BTreeMap;

use glance_core::Timestamp;

/// A provider counts as in use this long after its figures last changed.
pub const IN_USE_SECONDS: i64 = 10 * 60;
/// A pinned provider returns to automatic after this long without interaction.
pub const PIN_SECONDS: i64 = 5 * 60;
/// Most providers featured side by side when the main one is unknown.
pub const MAX_FEATURED: usize = 3;

/// Shown large whenever its figures are known; the others are tiles beside it.
pub const PRIMARY: ProviderId = ProviderId::Claude;

/// Known providers. The declaration order is the fixed display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProviderId {
    /// Claude Code, from the helper topic `ai.claude`.
    Claude,
    /// Codex, from the helper topic `ai.codex`.
    Codex,
    /// OpenCode Go, from the helper topic `ai.opencode`.
    OpenCodeGo,
}

impl ProviderId {
    /// Every provider in display order.
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::OpenCodeGo];

    /// Stable id passed to and from the UI.
    pub fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCodeGo => "opencode",
        }
    }

    /// The provider with this UI id.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.key() == key)
    }

    /// Plain display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCodeGo => "OpenCode Go",
        }
    }

    /// Accent colour of the provider's dot, as `0xRRGGBB`.
    pub fn accent(self) -> u32 {
        match self {
            Self::Claude => 0x00f0_9a72,
            Self::Codex => 0x0068_d8c0,
            Self::OpenCodeGo => 0x00b4_a2ff,
        }
    }
}

/// Days in [`AiActivity`].
pub const ACTIVITY_DAYS: usize = 7;

/// What one tool did on one day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DayActivity {
    /// Tokens the models wrote.
    pub written: u64,
    /// Tokens the models read, cached ones included.
    pub read: u64,
    /// Answers.
    pub replies: u64,
    /// Sessions with an answer that day.
    pub sessions: u64,
}

/// Recent use of the coding tools, from the helper topic `ai.activity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiActivity {
    /// The last day of every tool's list.
    pub day: jiff::civil::Date,
    /// Days per tool, oldest first.
    pub tools: Vec<(ProviderId, [DayActivity; ACTIVITY_DAYS])>,
    /// Model ids with the tokens they wrote in all these days, busiest first.
    pub models: Vec<(String, u64)>,
}

/// One usage window of a provider.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageMeter {
    /// Window name such as `5-hour`.
    pub label: String,
    /// Percent used, 0..=100.
    pub pct: f64,
    /// When the window resets, if reported.
    pub resets_at: Option<Timestamp>,
    /// The provider refuses requests for this window.
    pub limited: bool,
}

/// One provider's latest figures, shortest window first.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageProvider {
    /// Which provider.
    pub id: ProviderId,
    /// Display name.
    pub name: String,
    /// When the figures were taken.
    pub at: Timestamp,
    /// Usage windows, shortest first; never empty.
    pub meters: Vec<UsageMeter>,
    /// Problem refreshing figures that are otherwise still shown.
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
struct Entry {
    provider: UsageProvider,
    /// `at` of the first observation; orders providers that never changed.
    seeded: Timestamp,
    changed: Option<Timestamp>,
}

/// Remembers each provider's last figures and when they last changed.
#[derive(Clone, Debug, Default)]
pub struct UsageFocus {
    entries: BTreeMap<ProviderId, Entry>,
    /// The last known activity; it stays when the helper stops sending it.
    pub activity: Option<AiActivity>,
    pinned: Option<(ProviderId, Timestamp)>,
}

/// True when the figure moved because of use, not because the window reset.
fn used(old: &UsageMeter, new: &UsageMeter, now: Timestamp) -> bool {
    if (new.pct - old.pct).abs() < 0.01 {
        return false;
    }
    if new.pct > old.pct {
        return true;
    }
    let passed = old.resets_at.is_some_and(|reset| reset <= now);
    let moved = match (old.resets_at, new.resets_at) {
        (Some(before), Some(after)) => after.as_second() > before.as_second().saturating_add(60),
        _ => false,
    };
    !(passed || moved)
}

impl UsageFocus {
    /// Records a provider's latest figures. They stay until replaced or forgotten.
    pub fn observe(&mut self, provider: &UsageProvider, now: Timestamp) {
        match self.entries.get_mut(&provider.id) {
            Some(entry) => {
                let changed = provider.meters.iter().any(|new| {
                    entry
                        .provider
                        .meters
                        .iter()
                        .find(|old| old.label == new.label)
                        .is_some_and(|old| used(old, new, now))
                });
                if changed {
                    entry.changed = Some(now);
                }
                entry.provider = provider.clone();
            }
            None => {
                self.entries.insert(
                    provider.id,
                    Entry {
                        provider: provider.clone(),
                        seeded: provider.at,
                        changed: None,
                    },
                );
            }
        }
    }

    /// Drops a provider whose source was removed.
    pub fn forget(&mut self, id: ProviderId) {
        self.entries.remove(&id);
        if self.pinned() == Some(id) {
            self.pinned = None;
        }
    }

    /// Features one known provider alone.
    pub fn pin(&mut self, id: ProviderId, now: Timestamp) {
        if self.entries.contains_key(&id) {
            self.pinned = Some((id, now));
        }
    }

    /// Returns to automatic.
    pub fn unpin(&mut self) {
        self.pinned = None;
    }

    /// Restarts the pin timeout after an interaction.
    pub fn touch(&mut self, now: Timestamp) {
        if let Some((_, at)) = &mut self.pinned {
            *at = now;
        }
    }

    /// Releases a pin that has timed out.
    pub fn expire(&mut self, now: Timestamp) {
        if self
            .pinned
            .is_some_and(|(_, at)| now.as_second().saturating_sub(at.as_second()) >= PIN_SECONDS)
        {
            self.pinned = None;
        }
    }

    /// The pinned provider, if any.
    pub fn pinned(&self) -> Option<ProviderId> {
        self.pinned.map(|(id, _)| id)
    }

    /// All known providers in display order.
    pub fn providers(&self) -> impl Iterator<Item = &UsageProvider> {
        self.entries.values().map(|entry| &entry.provider)
    }

    /// Providers to feature, in display order: the pinned one, else [`PRIMARY`],
    /// else the ones in use.
    pub fn featured(&self, now: Timestamp) -> Vec<ProviderId> {
        if let Some(id) = self.pinned() {
            return vec![id];
        }
        if self.entries.contains_key(&PRIMARY) {
            return vec![PRIMARY];
        }
        // Most recent first; ties keep the display order.
        let mut recent: Vec<(&ProviderId, &Entry)> = self.entries.iter().collect();
        recent.sort_by_key(|(_, entry)| std::cmp::Reverse((entry.changed, entry.seeded)));
        let in_use = recent
            .iter()
            .filter(|(_, entry)| {
                entry.changed.is_some_and(|at| {
                    now.as_second().saturating_sub(at.as_second()) < IN_USE_SECONDS
                })
            })
            .count();
        let mut featured: Vec<ProviderId> = recent
            .iter()
            .take(in_use.clamp(1, MAX_FEATURED))
            .map(|(id, _)| **id)
            .collect();
        featured.sort();
        featured
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use ProviderId::{Claude, Codex, OpenCodeGo};

    fn t(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_000_000 + seconds).unwrap()
    }

    fn provider(id: ProviderId, at: i64, pct: f64, reset: i64) -> UsageProvider {
        UsageProvider {
            id,
            name: id.name().to_owned(),
            at: t(at),
            meters: vec![UsageMeter {
                label: "5-hour".to_owned(),
                pct,
                resets_at: Some(t(reset)),
                limited: false,
            }],
            error: None,
        }
    }

    /// Codex and OpenCode Go only, so no provider is the main one.
    fn seeded() -> UsageFocus {
        let mut focus = UsageFocus::default();
        focus.observe(&provider(Codex, -100, 20.0, 9_000), t(0));
        focus.observe(&provider(OpenCodeGo, -200, 30.0, 9_000), t(0));
        focus
    }

    #[test]
    fn claude_code_is_the_main_provider_whenever_it_is_known() {
        let mut focus = seeded();
        focus.observe(&provider(Claude, -9_000, 10.0, 9_000), t(0));
        assert_eq!(focus.featured(t(0)), vec![Claude]);
        // Others in use stay beside it.
        focus.observe(&provider(Codex, 10, 21.0, 9_000), t(10));
        focus.observe(&provider(OpenCodeGo, 20, 31.0, 9_000), t(20));
        assert_eq!(focus.featured(t(20)), vec![Claude]);
        // A tap still shows another one until the pin ends.
        focus.pin(Codex, t(30));
        assert_eq!(focus.featured(t(30)), vec![Codex]);
        focus.unpin();
        assert_eq!(focus.featured(t(31)), vec![Claude]);
        focus.forget(Claude);
        assert_eq!(focus.featured(t(31)), vec![Codex, OpenCodeGo]);
    }

    #[test]
    fn first_observation_is_not_a_change_and_newest_at_leads() {
        assert_eq!(seeded().featured(t(0)), vec![Codex]);
        assert!(UsageFocus::default().featured(t(0)).is_empty());
        // A newer `at` or a new reset time alone changes nothing.
        let mut focus = seeded();
        focus.observe(&provider(OpenCodeGo, 50, 30.0, 12_000), t(60));
        assert_eq!(focus.featured(t(60)), vec![Codex]);
    }

    #[test]
    fn a_change_leads_and_stays_after_ten_minutes() {
        let mut focus = seeded();
        focus.observe(&provider(OpenCodeGo, 60, 32.0, 9_000), t(60));
        assert_eq!(focus.featured(t(61)), vec![OpenCodeGo]);
        assert_eq!(focus.featured(t(60 + IN_USE_SECONDS)), vec![OpenCodeGo]);
    }

    #[test]
    fn a_window_reset_is_not_use() {
        let mut focus = seeded();
        // The reset moved on.
        focus.observe(&provider(OpenCodeGo, 60, 0.0, 27_000), t(60));
        assert_eq!(focus.featured(t(60)), vec![Codex]);
        // The old reset time passed.
        let mut focus = seeded();
        focus.observe(&provider(OpenCodeGo, 9_100, 0.0, 9_000), t(9_100));
        assert_eq!(focus.featured(t(9_100)), vec![Codex]);
        // A drop inside the same window is a change.
        let mut focus = seeded();
        focus.observe(&provider(OpenCodeGo, 300, 29.0, 9_000), t(300));
        assert_eq!(focus.featured(t(300)), vec![OpenCodeGo]);
    }

    #[test]
    fn in_use_expires_after_ten_minutes() {
        let mut focus = seeded();
        focus.observe(&provider(OpenCodeGo, 0, 31.0, 9_000), t(0));
        focus.observe(&provider(Codex, 300, 21.0, 9_000), t(300));
        assert_eq!(focus.featured(t(599)), vec![Codex, OpenCodeGo]);
        assert_eq!(focus.featured(t(600)), vec![Codex]);
    }

    #[test]
    fn providers_in_use_keep_fixed_order_without_flip_flop() {
        let mut focus = seeded();
        focus.observe(&provider(OpenCodeGo, 10, 31.0, 90_000), t(10));
        focus.observe(&provider(Codex, 20, 21.0, 90_000), t(20));
        for step in 0..40_i64 {
            let now = 30 + step * 60;
            let pct = 40.0 + f64::from(i32::try_from(step).unwrap());
            let id = if step % 2 == 0 { OpenCodeGo } else { Codex };
            focus.observe(&provider(id, now, pct, 90_000), t(now));
            assert_eq!(
                focus.featured(t(now)),
                vec![Codex, OpenCodeGo],
                "step {step}"
            );
        }
    }

    #[test]
    fn pin_unpin_and_timeout() {
        let mut focus = seeded();
        focus.observe(&provider(Codex, 0, 25.0, 9_000), t(0));
        focus.pin(OpenCodeGo, t(0));
        assert_eq!(focus.featured(t(1)), vec![OpenCodeGo]);
        focus.unpin();
        assert_eq!(focus.featured(t(1)), vec![Codex]);
        focus.pin(OpenCodeGo, t(0));
        focus.touch(t(200));
        focus.expire(t(200 + PIN_SECONDS - 1));
        assert_eq!(focus.pinned(), Some(OpenCodeGo));
        focus.expire(t(200 + PIN_SECONDS));
        assert_eq!(focus.pinned(), None);
        focus.pin(OpenCodeGo, t(0));
        focus.forget(OpenCodeGo);
        assert_eq!(focus.pinned(), None);
        focus.pin(Claude, t(0));
        assert_eq!(focus.pinned(), None, "unknown providers cannot be pinned");
    }
}
