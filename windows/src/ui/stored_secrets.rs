//! Stored secrets tab: lists the secrets saved under `<data dir>\secrets` by name, with only a
//! masked hint of each value. Reveal asks Windows Hello (UserConsentVerifier) first; when Windows
//! Hello is not set up the value is refused, never shown after a plain confirmation.
//!
//! **Threads.** The Windows Hello check runs on a worker thread (the blocking wait would freeze the
//! window). That thread only calls WinRT, stores the outcome in [`CONSENT`] and posts `WM_HELLO`
//! to the main window; it never touches a control or the app state. The revealed value is put
//! only into the read-only field and is never logged.

#![allow(unsafe_code)]

use std::path::PathBuf;
use std::sync::Mutex;

use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

use super::WM_HELLO;
use super::controls::{Builder, show_all};
use super::listview;
use super::theme::Theme;
use super::win::{self, Rect};

const ID_LIST: u16 = 420;
const ID_REVEAL: u16 = 421;
const ID_VALUE: u16 = 422;

/// Ids from here on are the page's muted hint labels.
const HINT_BASE: u16 = 1000;

/// Four bullets plus the last 4 characters, or just bullets for short values.
pub fn hint_for(value: &str) -> String {
    const BULLETS: &str = "\u{2022}\u{2022}\u{2022}\u{2022}";
    if value.chars().count() <= 4 {
        return BULLETS.to_string();
    }
    let mut tail: Vec<char> = value.chars().rev().take(4).collect();
    tail.reverse();
    let tail: String = tail.into_iter().collect();
    format!("{BULLETS}{tail}")
}

/// What the Windows Hello worker found; handed to the UI thread through [`CONSENT`].
pub enum ConsentOutcome {
    /// The user verified; carries the name of the secret whose reveal was requested.
    Verified(String),
    /// Windows Hello ran but did not verify the user.
    Refused,
    /// Windows Hello is not available or not set up for this user.
    NotSetup,
    /// The check failed before a verdict was reached.
    Failed(String),
}

/// The last worker result, waiting for `WM_HELLO` on the UI thread: `(name, outcome)`.
static CONSENT: Mutex<Option<(String, ConsentOutcome)>> = Mutex::new(None);

/// Takes the pending verification result, if any.
pub fn take_consent() -> Option<(String, ConsentOutcome)> {
    CONSENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

fn store_consent(name: String, outcome: ConsentOutcome) {
    let mut slot = CONSENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = Some((name, outcome));
}

/// The WinRT half of the check, run only on the worker thread.
fn verify_in_windows_hello(name: &str) -> ConsentOutcome {
    // COM may already be initialised differently on this thread; WinRT still works then, so only
    // balance CoUninitialize when CoInitializeEx itself succeeded.
    let initialised = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let outcome = check_with_windows_hello(name);
    if initialised {
        // SAFETY: balances the successful CoInitializeEx on this same thread.
        unsafe { CoUninitialize() };
    }
    outcome
}

fn check_with_windows_hello(name: &str) -> ConsentOutcome {
    let availability = match UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|operation| operation.join())
    {
        Ok(availability) => availability,
        Err(error) => return ConsentOutcome::Failed(error.to_string()),
    };
    if availability != UserConsentVerifierAvailability::Available {
        return ConsentOutcome::NotSetup;
    }
    let message = HSTRING::from("Glance Helper wants to reveal a stored secret.");
    let result = match UserConsentVerifier::RequestVerificationAsync(&message)
        .and_then(|operation| operation.join())
    {
        Ok(result) => result,
        Err(error) => return ConsentOutcome::Failed(error.to_string()),
    };
    if result == UserConsentVerificationResult::Verified {
        ConsentOutcome::Verified(name.to_string())
    } else {
        ConsentOutcome::Refused
    }
}

/// Starts the Windows Hello check for `name` on a worker thread; the result arrives as `WM_HELLO`.
fn request_consent(owner: HWND, name: String) {
    let target = owner.0 as isize;
    let worker_name = name.clone();
    let spawned = std::thread::Builder::new()
        .name("glance-hello".to_string())
        .spawn(move || {
            let outcome = verify_in_windows_hello(&worker_name);
            store_consent(worker_name, outcome);
            win::post_raw(target, WM_HELLO, 0, 0);
        });
    if let Err(error) = spawned {
        store_consent(name, ConsentOutcome::Failed(error.to_string()));
        win::post_raw(target, WM_HELLO, 0, 0);
    }
}

/// The stored secrets page.
pub struct SecretsPage {
    /// Every child control of the page (shown and hidden together).
    pub controls: Vec<HWND>,
    list: HWND,
    reveal: HWND,
    value: HWND,
    hint: HWND,
    status: HWND,
    names: Vec<String>,
    pending: Option<String>,
    visible: bool,
    area: Rect,
    dpi: u32,
    data_dir: PathBuf,
}

impl SecretsPage {
    /// Creates the page hidden; `data_dir` is the helper's config data folder.
    pub fn create(owner: HWND, theme: Theme, data_dir: PathBuf) -> Self {
        let mut controls = Vec::new();
        let mut b = Builder::new(owner, theme, &mut controls, HINT_BASE);
        let list = b.list(ID_LIST, win::LVS_SINGLESEL);
        let reveal = b.button("Reveal", ID_REVEAL);
        let value = b.edit(ID_VALUE, win::ES_READONLY);
        let hint = b.hint(
            "Values are encrypted for this Windows user. Revealing one asks Windows Hello; \
             without Windows Hello set up, secrets stay hidden.",
        );
        let status = b.label("");
        listview::add_column(list, 0, "Name", 220);
        listview::add_column(list, 1, "Last characters", 140);
        Self {
            controls,
            list,
            reveal,
            value,
            hint,
            status,
            names: Vec::new(),
            pending: None,
            visible: false,
            area: Rect::default(),
            dpi: 96,
            data_dir,
        }
    }

    /// Shows or hides the page; when shown, reloads the list and clears the revealed value.
    pub fn show(&mut self, visible: bool) {
        self.visible = visible;
        show_all(&self.controls, visible);
        if visible {
            self.refresh_list();
            win::clear_secret_field(self.value);
            win::set_text(self.status, "");
        }
    }

    /// Rebuilds the rows from the secrets folder: each name and a masked hint of its value.
    pub fn refresh_list(&mut self) {
        listview::clear(self.list);
        self.names = crate::secrets::list_secrets(&self.data_dir);
        for name in &self.names {
            let hint = match crate::secrets::load_secret(&self.data_dir, name) {
                Ok(Some(value)) => hint_for(&value),
                Ok(None) => "missing".to_string(),
                Err(_) => "unreadable".to_string(),
            };
            listview::add_row(self.list, &[name.clone(), hint]);
        }
    }

    /// Places the list on top, the Reveal row under it, then the hint and the status line.
    pub fn layout(&mut self, area: Rect, dpi: u32) {
        self.area = area;
        self.dpi = dpi;
        let s = |v| win::scale(v, dpi);
        let list_h = area.h * 65 / 100;
        win::place(self.list, Rect::new(area.x, area.y, area.w, list_h));
        let hint_w = s(140).min(area.w / 3);
        listview::set_column_width(self.list, 0, area.w - hint_w - s(8));
        listview::set_column_width(self.list, 1, hint_w);
        let row_y = area.y + list_h + s(12);
        let button_w = s(110);
        let button_h = s(28);
        win::place(self.reveal, Rect::new(area.x, row_y, button_w, button_h));
        win::place(
            self.value,
            Rect::new(
                area.x + button_w + s(8),
                row_y,
                area.w - button_w - s(8),
                button_h,
            ),
        );
        let hint_y = row_y + button_h + s(10);
        win::place(self.hint, Rect::new(area.x, hint_y, area.w, s(40)));
        win::place(
            self.status,
            Rect::new(area.x, hint_y + s(44), area.w, s(44)),
        );
    }

    /// Handles the Reveal button; other ids return false so the main command chain continues.
    pub fn on_command(&mut self, id: u16, owner: HWND) -> bool {
        if id != ID_REVEAL {
            return false;
        }
        if self.pending.is_some() {
            return true;
        }
        let selected = listview::selected(self.list).and_then(|index| self.names.get(index));
        let Some(name) = selected.cloned() else {
            win::set_text(self.status, "Select a secret first.");
            return true;
        };
        win::clear_secret_field(self.value);
        win::set_text(self.status, "Asking Windows Hello\u{2026}");
        win::enable(self.reveal, false);
        self.pending = Some(name.clone());
        request_consent(owner, name);
        true
    }

    /// Applies the Windows Hello result on the UI thread (`WM_HELLO`).
    pub fn on_consent_done(&mut self) {
        let Some((_name, outcome)) = take_consent() else {
            return;
        };
        self.pending = None;
        win::enable(self.reveal, true);
        win::clear_secret_field(self.value);
        match outcome {
            ConsentOutcome::Verified(name) => {
                let text = match crate::secrets::load_secret(&self.data_dir, &name) {
                    Ok(Some(value)) => {
                        win::set_text(self.value, value.as_str());
                        format!("Revealed '{name}'.")
                    }
                    Ok(None) => "The secret is gone; refresh the list.".to_string(),
                    Err(error) => error,
                };
                win::set_text(self.status, &text);
            }
            ConsentOutcome::Refused => win::set_text(
                self.status,
                "Windows Hello did not verify; the secret stays hidden.",
            ),
            ConsentOutcome::NotSetup => win::set_text(
                self.status,
                "Set up Windows Hello (Settings \u{2192} Accounts \u{2192} Sign-in options) to \
                 reveal secrets.",
            ),
            ConsentOutcome::Failed(error) => {
                win::set_text(self.status, &format!("Windows Hello failed: {error}"));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn hint_shows_four_bullets_and_the_last_four_characters() {
        assert_eq!(
            hint_for("ghp_abcdef"),
            "\u{2022}\u{2022}\u{2022}\u{2022}cdef"
        );
        assert_eq!(hint_for("abcde"), "\u{2022}\u{2022}\u{2022}\u{2022}bcde");
    }

    #[test]
    fn hint_hides_short_values_completely() {
        for value in ["", "a", "abc", "abcd"] {
            assert_eq!(
                hint_for(value),
                "\u{2022}\u{2022}\u{2022}\u{2022}",
                "{value}"
            );
        }
    }

    #[test]
    fn hint_counts_characters_not_bytes() {
        // Four multi-byte characters: still hidden.
        assert_eq!(
            hint_for("\u{e9}\u{e9}\u{e9}\u{e9}"),
            "\u{2022}\u{2022}\u{2022}\u{2022}"
        );
        // Five multi-byte characters: the last four are shown.
        assert_eq!(
            hint_for("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"),
            "\u{2022}\u{2022}\u{2022}\u{2022}\u{e9}\u{e9}\u{e9}\u{e9}"
        );
        // Mixed widths, including a 4-byte character.
        assert_eq!(
            hint_for("a\u{e9}\u{1f511}b\u{e9}"),
            "\u{2022}\u{2022}\u{2022}\u{2022}\u{e9}\u{1f511}b\u{e9}"
        );
    }
}
