//! The phone's Shortcuts page: a fixed list of named actions on this PC. The phone sends only an
//! id from this list, never a command, path or argument.

// Turning the monitor off and locking are C APIs.
#![allow(unsafe_code)]

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

use glance_helper_core::{ActionFuture, ActionPermission, BoxFuture, Module, ModuleContext};
use glance_protocol::{Action, Ident, Module as ModuleInfo};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND,
};

/// What an action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    /// Opens an app or address the way a double click in Explorer does.
    Open(&'static str),
    /// Locks the PC.
    Lock,
    /// Turns the monitor off until the mouse or keyboard is used.
    MonitorOff,
}

/// The ids are those of the tiles in `sample_shortcuts` of the phone app. Its Mute tile uses the
/// media module's action.
const ACTIONS: [(&str, &str, Does); 10] = [
    (
        "terminal",
        "Terminal",
        Does::Open(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
    ),
    (
        "explorer",
        "File Explorer",
        Does::Open("shell:MyComputerFolder"),
    ),
    ("vscode", "VS Code", Does::Open("vscode:")),
    ("browser", "Browser", Does::Open("https://www.google.com/")),
    (
        "applemusic",
        "Apple Music",
        Does::Open(r"shell:AppsFolder\AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
    ),
    ("settings", "Settings", Does::Open("ms-settings:")),
    ("snip", "Snipping Tool", Does::Open("ms-screenclip:")),
    (
        "taskmgr",
        "Task Manager",
        Does::Open(r"C:\Windows\System32\Taskmgr.exe"),
    ),
    ("monitoroff", "Monitor off", Does::MonitorOff),
    ("lock", "Lock", Does::Lock),
];

/// Runs the Shortcuts tiles.
pub struct ActionsModule {
    info: ModuleInfo,
}

impl ActionsModule {
    /// Creates the module.
    pub fn new() -> Result<Self, &'static str> {
        let actions = ACTIONS
            .iter()
            .map(|(id, label, _)| {
                Ident::parse(id).map(|id| Action {
                    id,
                    label: (*label).to_owned(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "invalid action id")?;
        Ok(Self {
            info: ModuleInfo {
                id: Ident::parse("actions").map_err(|_| "invalid module id")?,
                topics: Vec::new(),
                actions,
            },
        })
    }
}

fn find(id: &str) -> Option<Does> {
    ACTIONS
        .iter()
        .find(|(action, _, _)| *action == id)
        .map(|(_, _, does)| *does)
}

fn start(program: &str, args: &[&str]) -> Result<(), String> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not start it: {}", error.kind()))
}

fn run(does: Does) -> Result<(), String> {
    match does {
        Does::Open(target) => start(r"C:\Windows\explorer.exe", &[target]),
        Does::Lock => start(
            r"C:\Windows\System32\rundll32.exe",
            &["user32.dll,LockWorkStation"],
        ),
        Does::MonitorOff => {
            // SAFETY: posts a plain message without pointers.
            unsafe {
                PostMessageW(
                    Some(HWND_BROADCAST),
                    WM_SYSCOMMAND,
                    WPARAM(SC_MONITORPOWER as usize),
                    LPARAM(2),
                )
            }
            .map_err(|error| error.message())
        }
    }
}

impl Module for ActionsModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, _ctx: ModuleContext) -> BoxFuture<'_, ()> {
        Box::pin(std::future::pending())
    }

    fn handle_action(&self, action: &Ident) -> ActionFuture<'_> {
        let does = find(action.as_str());
        Box::pin(async move { run(does.ok_or("unknown action")?) })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_ids_do_something() {
        let module = ActionsModule::new().unwrap();
        assert_eq!(module.info().actions.len(), ACTIONS.len());
        assert_eq!(find("lock"), Some(Does::Lock));
        for id in ["", "cmd", "Lock", r"C:\Windows\notepad.exe"] {
            assert_eq!(find(id), None);
        }
    }
}
