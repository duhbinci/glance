//! Showing a stored secret: the masked hint in the list, and the Windows Hello check
//! (UserConsentVerifier) that has to pass before a value is shown. Without Windows Hello set up
//! the value is refused, never shown after a plain confirmation.
//!
//! **Threads.** The Windows Hello check runs on a worker thread (the blocking wait would freeze the
//! window). That thread only calls WinRT, stores the outcome in [`CONSENT`] and posts `WM_HELLO`
//! to the message window; it never touches the window or the app state.

#![allow(unsafe_code)]

use std::sync::Mutex;

use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

use super::WM_HELLO;
use super::win;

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
pub fn request_consent(owner: HWND, name: String) {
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
