//! What differs between Linux and the Mac: where files are, and how the helper is started.
//!
//! On the Mac the menu bar app runs the helper. On Linux it is a systemd user service that this
//! program writes, so it keeps running when the window is closed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::settings;

pub const MAC: bool = cfg!(target_os = "macos");
#[cfg(not(target_os = "macos"))]
const SERVICE: &str = "glance-helper.service";

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// A base folder from the environment, or its usual place under the home folder.
#[cfg(not(target_os = "macos"))]
fn base(variable: &str, usual: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(usual))
}

#[cfg(target_os = "macos")]
fn folder() -> PathBuf {
    home().join("Library/Application Support/Glance Helper")
}

/// The settings file.
pub fn config_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    return folder().join("config.toml");
    #[cfg(not(target_os = "macos"))]
    base("XDG_CONFIG_HOME", ".config").join("glance-helper/config.toml")
}

fn usual_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    return folder().join("data");
    #[cfg(not(target_os = "macos"))]
    base("XDG_DATA_HOME", ".local/share").join("glance-helper")
}

/// The helper's control socket, for the settings as they are now.
pub fn socket() -> PathBuf {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| settings::data_dir(&text))
        .unwrap_or_else(usual_data_dir)
        .join("control.sock")
}

/// Replaces a file in one step, so the helper never reads half of it.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let new = path.with_extension("toml.new");
    std::fs::write(&new, text)?;
    if let Ok(old) = std::fs::metadata(path) {
        std::fs::set_permissions(&new, old.permissions())?;
    }
    std::fs::rename(&new, path)
}

/// Opens a file with the program the user has for it.
pub fn open_file(path: &Path) {
    let mut command = if MAC {
        let mut command = Command::new("open");
        command.arg("-t");
        command
    } else {
        Command::new("xdg-open")
    };
    let started = command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = started {
        std::thread::spawn(move || child.wait());
    }
}

/// What the helper wrote before it stopped, when it is not there to ask.
pub fn last_log() -> Vec<String> {
    let text = if MAC {
        std::fs::read(home().join("Library/Logs/Glance Helper.log")).unwrap_or_default()
    } else {
        Command::new("journalctl")
            .args(["--user", "-u", "glance-helper", "-n", "200", "-o", "cat"])
            .args(["--no-pager", "--quiet"])
            .output()
            .map(|output| output.stdout)
            .unwrap_or_default()
    };
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(500)..]
        .iter()
        .map(|line| (*line).to_string())
        .collect()
}

/// The menu bar app keeps the helper running.
#[cfg(target_os = "macos")]
pub fn start_helper() -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn autostart() -> bool {
    false
}

#[cfg(target_os = "macos")]
pub fn set_autostart(_on: bool) -> Result<(), String> {
    Ok(())
}

/// Turns this process into the helper; returns only when that failed.
pub fn run_helper() -> String {
    use std::os::unix::process::CommandExt;
    let program = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.parent()?.join("glance-helper")));
    let Some(program) = program else {
        return "could not find glance-helper".to_string();
    };
    let error = Command::new(&program)
        .args(["run", "--config"])
        .arg(config_path())
        .exec();
    format!("could not start {}: {error}", program.display())
}

#[cfg(not(target_os = "macos"))]
mod linux {
    use super::{Command, PathBuf, SERVICE, Stdio, base, config_path, settings, usual_data_dir};

    /// The file to start this program by: the AppImage itself, not where it is mounted.
    fn launcher() -> Option<PathBuf> {
        std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
    }

    /// Quoted for a unit file, where `%` and `$` have a meaning too.
    pub(super) fn unit(program: &str) -> String {
        let quoted = program
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$");
        format!(
            "# Written by Glance Helper.\n[Unit]\nDescription=Glance helper\n\n[Service]\n\
             ExecStart=\"{quoted}\" --run-helper\nRestart=on-failure\nRestartSec=5\n\n\
             [Install]\nWantedBy=default.target\n"
        )
    }

    fn systemctl(args: &[&str]) -> bool {
        Command::new("systemctl")
            .arg("--user")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn computer_name() -> String {
        std::fs::read_to_string("/etc/hostname")
            .or_else(|_| std::fs::read_to_string("/proc/sys/kernel/hostname"))
            .map(|name| name.trim().chars().take(64).collect::<String>())
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Linux".to_string())
    }

    fn write_unit() -> Result<(), String> {
        let program = launcher().ok_or("could not find this program")?;
        let path = base("XDG_CONFIG_HOME", ".config")
            .join("systemd/user")
            .join(SERVICE);
        let text = unit(&program.to_string_lossy());
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            return Ok(());
        }
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
        systemctl(&["daemon-reload"]);
        Ok(())
    }

    pub fn start_helper() -> Result<(), String> {
        let config = config_path();
        if !config.exists() {
            let data = usual_data_dir();
            let text = settings::first(&computer_name(), &data.to_string_lossy());
            super::write(&config, &text)
                .map_err(|error| format!("could not write {}: {error}", config.display()))?;
        }
        write_unit()?;
        if systemctl(&["restart", SERVICE]) {
            return Ok(());
        }
        // No systemd: run it on its own, until the computer is turned off.
        use std::os::unix::process::CommandExt;
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        Command::new(program)
            .arg("--run-helper")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("could not start the helper: {error}"))
    }

    pub fn autostart() -> bool {
        systemctl(&["is-enabled", "--quiet", SERVICE])
    }

    pub fn set_autostart(on: bool) -> Result<(), String> {
        write_unit()?;
        if systemctl(&[if on { "enable" } else { "disable" }, SERVICE]) {
            Ok(())
        } else {
            Err("systemd did not take the change".to_string())
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub use linux::{autostart, set_autostart, start_helper};

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    #[test]
    fn the_service_starts_a_program_with_odd_characters() {
        let unit = super::linux::unit("/home/me/My 100% \"apps\"/$x");
        assert!(unit.contains("ExecStart=\"/home/me/My 100%% \\\"apps\\\"/$$x\" --run-helper\n"));
    }
}
