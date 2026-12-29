//! Settings > API keys: save or remove the OpenCode Go key and the GitHub token.
//!
//! Keys go straight from the masked field into the secret store; the field is
//! cleared after a save and only the last four characters are ever shown. Store
//! work runs on the [`crate::secret_jobs`] thread, so the page reports a result
//! only once the store has answered.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use glance_calendar::SecretString;
use slint::{ComponentHandle, SharedString};

use crate::GlanceApp;
use crate::remote::{KeyKind, KeyStore, RemoteSnapshot, RemoteWorker, SourceState};

/// Keeps the status refresh timer alive.
pub struct KeysRuntime {
    _timer: slint::Timer,
    worker: Option<RemoteWorker>,
}

impl KeysRuntime {
    /// Handle that makes the AI Usages and GitHub fetchers re-read their keys and fetch now.
    /// `None` when there is no network worker (snapshots and tests).
    pub fn worker(&self) -> Option<RemoteWorker> {
        self.worker.clone()
    }
}

fn kind_for(name: &str) -> Option<KeyKind> {
    match name {
        "opencode" => Some(KeyKind::OpenCodeGo),
        "github" => Some(KeyKind::Github),
        _ => None,
    }
}

fn source_line<T: Clone>(
    mask: Option<&str>,
    state: &SourceState<T>,
    empty: &str,
    noun: &str,
) -> String {
    let Some(mask) = mask else {
        return empty.to_owned();
    };
    let detail = match state {
        SourceState::NoKey | SourceState::Loading => "checking\u{2026}".to_owned(),
        SourceState::Ready(..) => "working".to_owned(),
        SourceState::Failed(message, _) => message.clone(),
    };
    format!("{noun} saved {mask} \u{00b7} {detail}")
}

/// Status lines for both keys, built from the shared snapshot.
pub fn status_lines(snapshot: &RemoteSnapshot) -> (String, String) {
    (
        source_line(
            snapshot.opencode_mask.as_deref(),
            &snapshot.opencode,
            "No key saved.",
            "Key",
        ),
        source_line(
            snapshot.github_mask.as_deref(),
            &snapshot.github,
            "No token saved.",
            "Token",
        ),
    )
}

fn apply(ui: &GlanceApp) {
    let snapshot = crate::remote::snapshot();
    let (opencode, github) = status_lines(&snapshot);
    ui.set_keys_opencode_status(SharedString::from(opencode));
    ui.set_keys_github_status(SharedString::from(github));
    ui.set_keys_opencode_saved(snapshot.opencode_mask.is_some());
    ui.set_keys_github_saved(snapshot.github_mask.is_some());
}

/// Queues a key change. After a successful one the masks are re-read and the fetcher woken at
/// once, then `done` gets the outcome on the UI thread.
fn change_key(
    ui: &GlanceApp,
    keys: &Arc<KeyStore>,
    worker: &Option<RemoteWorker>,
    change: impl FnOnce(&KeyStore) -> Result<(), String> + Send + 'static,
    failed: &'static str,
    done: impl FnOnce(&GlanceApp) -> String + 'static,
) {
    let keys = keys.clone();
    let worker = worker.clone();
    let weak = ui.as_weak();
    let job = move || {
        let result = change(&keys);
        if result.is_ok() {
            crate::remote::refresh_masks(&keys);
            if let Some(worker) = &worker {
                worker.wake();
            }
        }
        result
    };
    let queued = crate::secret_jobs::submit(job, move |result| {
        let result = result.unwrap_or_else(|| Err(failed.to_owned()));
        if let Err(error) = &result {
            crate::logs::record("keys", error);
        }
        let Some(ui) = weak.upgrade() else { return };
        let message = match result {
            Ok(()) => done(&ui),
            Err(error) => error,
        };
        ui.set_keys_message(SharedString::from(message));
        apply(&ui);
    });
    if queued.is_err() {
        crate::logs::record("keys", failed);
        ui.set_keys_message(SharedString::from(failed));
    }
}

/// Wires the API keys page and starts the background worker for `dir`.
pub fn attach(ui: &GlanceApp, dir: Option<&Path>, network: bool) -> KeysRuntime {
    let worker: Option<RemoteWorker> = if network {
        crate::remote::start(dir)
    } else {
        None
    };
    let keys = Arc::new(KeyStore::new(dir));
    apply(ui);
    {
        let weak = ui.as_weak();
        let keys = keys.clone();
        let worker = worker.clone();
        ui.on_keys_save(move |kind, value| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(kind) = kind_for(kind.as_str()) else {
                return;
            };
            let value = SecretString::new(value.as_str());
            let submitted = value.clone();
            ui.set_keys_message("Saving\u{2026}".into());
            change_key(
                &ui,
                &keys,
                &worker,
                move |keys| keys.save(kind, value.as_str()),
                "Could not save the key securely.",
                move |ui| {
                    // Keep anything typed while the save was running.
                    let input = match kind {
                        KeyKind::OpenCodeGo => ui.get_keys_opencode_input(),
                        KeyKind::Github => ui.get_keys_github_input(),
                    };
                    if input.as_str() == submitted.as_str() {
                        match kind {
                            KeyKind::OpenCodeGo => ui.set_keys_opencode_input("".into()),
                            KeyKind::Github => ui.set_keys_github_input("".into()),
                        }
                    }
                    "Saved. Checking it now.".to_owned()
                },
            );
        });
    }
    {
        let weak = ui.as_weak();
        let keys = keys.clone();
        let worker = worker.clone();
        ui.on_keys_remove(move |kind| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(kind) = kind_for(kind.as_str()) else {
                return;
            };
            ui.set_keys_message("Removing\u{2026}".into());
            change_key(
                &ui,
                &keys,
                &worker,
                move |keys| keys.remove(kind),
                "Could not remove the key.",
                |_| "Removed.".to_owned(),
            );
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_keys_opened(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_keys_message(SharedString::new());
                apply(&ui);
            }
        });
    }
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(2),
        move || {
            if let Some(ui) = weak.upgrade()
                && ui.get_keys_open()
            {
                apply(&ui);
            }
        },
    );
    KeysRuntime {
        _timer: timer,
        worker,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn status_lines_show_only_the_mask() {
        let empty = RemoteSnapshot::default();
        assert_eq!(
            status_lines(&empty),
            ("No key saved.".to_owned(), "No token saved.".to_owned())
        );
        let snap = RemoteSnapshot {
            opencode_mask: Some("\u{2022}\u{2022}\u{2022}\u{2022}abcd".to_owned()),
            opencode: SourceState::Failed("Key rejected".to_owned(), None),
            github_mask: Some("\u{2022}\u{2022}\u{2022}\u{2022}9876".to_owned()),
            github: SourceState::Loading,
        };
        let (opencode, github) = status_lines(&snap);
        assert_eq!(
            opencode,
            "Key saved \u{2022}\u{2022}\u{2022}\u{2022}abcd \u{00b7} Key rejected"
        );
        assert!(github.starts_with("Token saved \u{2022}\u{2022}\u{2022}\u{2022}9876"));
        assert_eq!(kind_for("github"), Some(KeyKind::Github));
        assert_eq!(kind_for("other"), None);
    }

    #[test]
    fn attach_saves_removes_and_reports_keys() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = std::env::temp_dir().join(format!(
            "glance-keys-ui-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ui = crate::test_platform::test_ui();
        let runtime = attach(&ui, Some(&dir), false);
        assert!(runtime.worker().is_none());

        // Unknown kinds are ignored.
        ui.invoke_keys_save("other".into(), "x".into());
        assert_eq!(ui.get_keys_message().as_str(), "");

        ui.set_keys_opencode_input("sk-opencode-1234".into());
        ui.invoke_keys_save("opencode".into(), "sk-opencode-1234".into());
        // Nothing is reported as saved before the store has answered.
        assert_eq!(ui.get_keys_message().as_str(), "Saving\u{2026}");
        assert_eq!(ui.get_keys_opencode_input().as_str(), "sk-opencode-1234");
        crate::secret_jobs::settle();
        assert_eq!(ui.get_keys_message().as_str(), "Saved. Checking it now.");
        assert_eq!(ui.get_keys_opencode_input().as_str(), "");
        assert!(ui.get_keys_opencode_saved());
        assert!(ui.get_keys_opencode_status().as_str().contains("1234"));
        assert_eq!(
            KeyStore::new(Some(&dir))
                .load(KeyKind::OpenCodeGo)
                .unwrap()
                .as_str(),
            "sk-opencode-1234"
        );

        ui.set_keys_github_input("typed since".into());
        ui.invoke_keys_save("github".into(), "ghp_token5678".into());
        crate::secret_jobs::settle();
        assert_eq!(ui.get_keys_github_input().as_str(), "typed since");
        assert!(ui.get_keys_github_saved());
        assert!(ui.get_keys_github_status().as_str().contains("5678"));

        ui.invoke_keys_remove("github".into());
        crate::secret_jobs::settle();
        assert_eq!(ui.get_keys_message().as_str(), "Removed.");
        assert!(!ui.get_keys_github_saved());
        assert!(KeyStore::new(Some(&dir)).load(KeyKind::Github).is_none());

        ui.invoke_keys_opened();
        assert_eq!(ui.get_keys_message().as_str(), "");

        // An invalid value is reported and not stored.
        ui.invoke_keys_save("opencode".into(), "bad value".into());
        crate::secret_jobs::settle();
        assert_eq!(
            ui.get_keys_message().as_str(),
            "Keys contain only letters, digits and symbols, no spaces."
        );
        assert_eq!(
            KeyStore::new(Some(&dir))
                .load(KeyKind::OpenCodeGo)
                .unwrap()
                .as_str(),
            "sk-opencode-1234"
        );
        // Save then remove, without waiting in between, ends removed.
        ui.invoke_keys_save("github".into(), "ghp_token9999".into());
        ui.invoke_keys_remove("github".into());
        crate::secret_jobs::settle();
        assert_eq!(ui.get_keys_message().as_str(), "Removed.");
        assert!(!ui.get_keys_github_saved());
        assert!(KeyStore::new(Some(&dir)).load(KeyKind::Github).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
