//! Keeps `adb reverse` in place for every USB phone so it can reach the helper on 127.0.0.1.

#![allow(unsafe_code)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::watch;
use windows::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SetErrorMode, THREAD_ERROR_MODE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

/// Win32 process flag that stops a console window from opening.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const POLL_EVERY: Duration = Duration::from_secs(5);
const ADB_LIMIT: Duration = Duration::from_secs(10);

/// Set while Windows is shutting down, restarting or signing out.
static SESSION_ENDING: AtomicBool = AtomicBool::new(false);

/// Notes that the Windows session is ending, or that the shutdown was cancelled.
///
/// Windows refuses to start programs in a session that is ending and shows an "Application Error
/// (0xc0000142)" box for each one, which holds up the shutdown. No adb is started from here on,
/// and any other program started meanwhile (it inherits the error mode) fails without a box.
pub fn set_session_ending(ending: bool) {
    SESSION_ENDING.store(ending, Ordering::Release);
    let mode = if ending {
        SEM_FAILCRITICALERRORS
    } else {
        THREAD_ERROR_MODE(0)
    };
    // SAFETY: only changes a flag of this process.
    unsafe { SetErrorMode(mode) };
}

/// Whether the Windows session is ending. Also asks Windows, because other programs may be told
/// about the shutdown before this one.
pub fn session_ending() -> bool {
    // SAFETY: plain query.
    SESSION_ENDING.load(Ordering::Acquire) || unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0
}

/// Returns serials of devices in state `device` from `adb devices` output.
pub fn parse_devices(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|line| !line.starts_with("List of devices") && !line.starts_with('*'))
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let serial = parts.next()?;
            (parts.next()? == "device").then(|| serial.to_string())
        })
        .collect()
}

/// Runs adb and returns its output; None when it failed or the Windows session is ending.
pub async fn run_adb(adb: &str, args: &[&str]) -> Option<String> {
    if session_ending() {
        return None;
    }
    let mut command = Command::new(adb);
    command
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(ADB_LIMIT, command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        _ => None,
    }
}

fn send_report(
    report: &AdbReport,
    last: &mut Option<AdbSnapshot>,
    devices: Vec<(String, bool)>,
    error: Option<String>,
) {
    let next = (devices, error);
    if last.as_ref() != Some(&next) {
        report(next.0.clone(), next.1.clone());
        *last = Some(next);
    }
}

/// Whether `adb reverse --list` output holds a reverse whose remote end is `spec`.
pub fn has_reverse(output: &str, spec: &str) -> bool {
    output.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let _device = parts.next();
        parts.next() == Some(spec)
    })
}

async fn add_reverse(adb: &str, serial: &str, spec: &str) -> bool {
    run_adb(adb, &["-s", serial, "reverse", spec, spec])
        .await
        .is_some()
}

/// Receives the adb state whenever it changes: ready USB devices as `(serial, reversed)`, and
/// an error text when adb itself could not be run.
type AdbSnapshot = (Vec<(String, bool)>, Option<String>);

/// Receives the adb state whenever it changes: see `reverse_loop`.
pub type AdbReport = Arc<dyn Fn(Vec<(String, bool)>, Option<String>) + Send + Sync>;

/// Polls adb every 5 s and keeps reverses in place until shutdown, then removes the ones it added.
/// `report` is called after a poll whenever the device list, a reverse state or the error changed.
/// A change on `wake` (a USB phone plugged in or removed) polls immediately instead of waiting.
pub async fn reverse_loop(
    adb: String,
    port: u16,
    mut shutdown: watch::Receiver<bool>,
    mut wake: watch::Receiver<u64>,
    report: AdbReport,
) {
    let spec = format!("tcp:{port}");
    let mut reversed: BTreeSet<String> = BTreeSet::new();
    // Devices whose last reverse attempt failed; a warning is logged once per change.
    let mut failing: BTreeSet<String> = BTreeSet::new();
    let mut warned_missing = false;
    let mut last_report: Option<AdbSnapshot> = None;
    loop {
        match run_adb(&adb, &["devices"]).await {
            Some(output) => {
                warned_missing = false;
                let present: BTreeSet<String> = parse_devices(&output).into_iter().collect();
                // Forget unplugged devices so the reverse is applied again on reconnect.
                for serial in reversed.iter().filter(|serial| !present.contains(*serial)) {
                    tracing::info!("USB phone {serial} disconnected");
                }
                reversed.retain(|serial| present.contains(serial));
                failing.retain(|serial| present.contains(serial));
                for serial in &present {
                    let ok = if reversed.contains(serial) {
                        // Known device: re-add the reverse if adb lost it (restart, re-auth).
                        match run_adb(&adb, &["-s", serial, "reverse", "--list"]).await {
                            Some(list) if has_reverse(&list, &spec) => true,
                            _ => add_reverse(&adb, serial, &spec).await,
                        }
                    } else {
                        add_reverse(&adb, serial, &spec).await
                    };
                    if ok {
                        if !reversed.contains(serial) || failing.contains(serial) {
                            tracing::info!(
                                "USB phone {serial} can reach the helper on port {port}"
                            );
                        }
                        reversed.insert(serial.clone());
                        failing.remove(serial);
                    } else if failing.insert(serial.clone()) {
                        tracing::warn!("could not set adb reverse for {serial}");
                    }
                }
                let devices = present
                    .iter()
                    .map(|serial| (serial.clone(), reversed.contains(serial)))
                    .collect();
                send_report(&report, &mut last_report, devices, None);
            }
            // Not an adb problem; polling goes on if the shutdown is cancelled.
            None if session_ending() => {}
            None => {
                if !warned_missing {
                    tracing::warn!("adb devices failed; is adb installed and on PATH?");
                    warned_missing = true;
                }
                send_report(
                    &report,
                    &mut last_report,
                    Vec::new(),
                    Some("adb could not be run; is it installed and on PATH?".to_string()),
                );
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(POLL_EVERY) => {}
            _ = shutdown.changed() => {}
            _ = wake.changed() => {}
        }
        if *shutdown.borrow() {
            break;
        }
    }
    for serial in &reversed {
        let _ = run_adb(&adb, &["-s", serial, "reverse", "--remove", &spec]).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_ready_devices() {
        let output = "* daemon started successfully\nList of devices attached\n\
                      ABC123\tdevice\nDEF456\tunauthorized\nemulator-5554\toffline\n\
                      GHI789\tdevice product:x model:y\n\n";
        assert_eq!(parse_devices(output), vec!["ABC123", "GHI789"]);
        assert!(parse_devices("List of devices attached\n\n").is_empty());
    }

    #[test]
    fn finds_reverse_in_list() {
        let list = "UsbFfs tcp:7777 tcp:7777\nhost-19 tcp:8000 tcp:9000\n";
        assert!(has_reverse(list, "tcp:7777"));
        assert!(has_reverse(list, "tcp:8000"));
        assert!(!has_reverse(list, "tcp:9000"));
        assert!(!has_reverse("", "tcp:7777"));
        // Lines with a single field have no remote end to match.
        assert!(!has_reverse("serial-only\n", "tcp:7777"));
    }

    #[test]
    fn device_lines_need_a_serial_and_a_state() {
        // A bare word has no state field and is skipped.
        assert!(parse_devices("ABC123\n").is_empty());
        // "device" is the only ready state; everything else is filtered out.
        assert_eq!(
            parse_devices("A\tdevice\nB\trecovery\nC\tsideload\nD\tdevice extra:field\n"),
            vec!["A", "D"]
        );
        // Header lines are dropped wherever they appear.
        assert_eq!(
            parse_devices("List of devices attached\nX device\n* daemon not running\n"),
            vec!["X"]
        );
    }

    #[test]
    fn reports_only_when_the_snapshot_changes() {
        use std::sync::Mutex;

        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let report: AdbReport = Arc::new(move |devices, error| {
            if let Ok(mut seen) = sink.lock() {
                seen.push((devices, error));
            }
        });
        let mut last: Option<AdbSnapshot> = None;
        let ready = vec![("ABC".to_string(), true)];
        send_report(&report, &mut last, ready.clone(), None);
        // The same snapshot is not sent twice.
        send_report(&report, &mut last, ready, None);
        send_report(&report, &mut last, vec![("ABC".to_string(), false)], None);
        let missing = Some("adb could not be run".to_string());
        send_report(&report, &mut last, Vec::new(), missing.clone());
        send_report(&report, &mut last, Vec::new(), missing);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1], (vec![("ABC".to_string(), false)], None));
        assert_eq!(seen[2].1, Some("adb could not be run".to_string()));
    }
}
