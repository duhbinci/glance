//! Glance helper for Windows: a tray app that shares media and system figures with a phone on the
//! USB cable.
//!
//! There is no command line. Two hidden flags exist: `--console` attaches a console and mirrors
//! the log there (for debugging), and `--tray` (what "Start with Windows" passes) is the same as
//! no flag.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod actions;
#[cfg(windows)]
mod adb;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod config;
#[cfg(windows)]
mod control;
#[cfg(windows)]
mod logbuf;
#[cfg(windows)]
mod provision;
#[cfg(windows)]
mod runtime;
#[cfg(windows)]
mod secrets;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let console = std::env::args().skip(1).any(|arg| arg == "--console");
    ui::run(console)
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("glance-helper for Windows only runs on Windows");
    std::process::ExitCode::FAILURE
}
