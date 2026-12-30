//! The window of the helper on Linux and the Mac. The helper itself is a program of its own
//! (`linux/`); this one shows its state, pairs phones and edits its settings.

mod client;
mod host;
mod settings;
mod window;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let page = match words.as_slice() {
        [] => 0,
        ["--page", "pair"] => window::PAIR,
        ["--page", "settings"] => window::SETTINGS,
        ["--run-helper"] => {
            eprintln!("{}", host::run_helper());
            return ExitCode::FAILURE;
        }
        ["--version"] => {
            println!("glance-window {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("usage: glance-window [--page pair|settings] [--run-helper]");
            return ExitCode::FAILURE;
        }
    };
    match window::run(page) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("could not open the window: {error}");
            ExitCode::FAILURE
        }
    }
}
