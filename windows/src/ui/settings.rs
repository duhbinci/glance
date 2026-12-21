//! Settings tab: helper name, port, adb path, modules, USB, autostart and the Claude tap file.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;

use super::controls::{Builder, Form, show_all};
use super::theme::Theme;
use super::win::{self, Rect};
use super::{defer, with_app};
use crate::config::{Config, validate};

const ID_NAME: u16 = 500;
const ID_PORT: u16 = 501;
const ID_ADB: u16 = 502;
const ID_ADB_BROWSE: u16 = 503;
const ID_MEDIA: u16 = 504;
const ID_SYSTEM: u16 = 505;
const ID_USB: u16 = 506;
const ID_AUTOSTART: u16 = 507;
const ID_TAP: u16 = 508;
const ID_TAP_BROWSE: u16 = 509;
const ID_SAVE: u16 = 510;
/// The inline error / result label.
pub const ID_MESSAGE: u16 = 511;

/// The form's values.
pub struct FormValues {
    pub name: String,
    pub port: String,
    pub adb: String,
    pub media: bool,
    pub system: bool,
    pub usb: bool,
    pub tap: String,
}

/// Applies the form to `base` and validates the result.
pub fn apply_form(base: &Config, form: &FormValues) -> Result<Config, String> {
    let port: u16 = form
        .port
        .trim()
        .parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| "The port must be a number from 1 to 65535.".to_string())?;
    let adb = form.adb.trim();
    let tap = form.tap.trim();
    let mut config = base.clone();
    config.name = form.name.trim().to_string();
    config.port = port;
    config.adb = if adb.is_empty() {
        "adb".to_string()
    } else {
        adb.to_string()
    };
    config.modules.media = form.media;
    config.modules.system = form.system;
    config.adb_enabled = form.usb;
    config.claude_tap_file = (!tap.is_empty()).then(|| PathBuf::from(tap));
    validate(&config)?;
    Ok(config)
}

pub struct SettingsPage {
    pub controls: Vec<HWND>,
    owner: HWND,
    name_label: HWND,
    name: HWND,
    port_label: HWND,
    port: HWND,
    adb_label: HWND,
    adb: HWND,
    adb_browse: HWND,
    modules_label: HWND,
    media: HWND,
    system: HWND,
    usb: HWND,
    autostart: HWND,
    tap_label: HWND,
    tap: HWND,
    tap_browse: HWND,
    save: HWND,
    message: HWND,
    paths: HWND,
}

impl SettingsPage {
    pub fn create(owner: HWND, theme: Theme) -> Self {
        let mut controls = Vec::new();
        let mut b = Builder::new(owner, theme, &mut controls, 960);
        let name_label = b.label("Helper name");
        let name = b.edit(ID_NAME, 0);
        let port_label = b.label("Port");
        let port = b.edit(ID_PORT, win::ES_NUMBER);
        let adb_label = b.label("adb path");
        let adb = b.edit(ID_ADB, 0);
        let adb_browse = b.button("Browse\u{2026}", ID_ADB_BROWSE);
        let modules_label = b.label("Share");
        let media = b.check("Media (now playing, volume)", ID_MEDIA);
        let system = b.check("System (CPU, memory, disks, GPU)", ID_SYSTEM);
        let usb = b.check("USB (adb reverse)", ID_USB);
        let autostart = b.check("Start with Windows", ID_AUTOSTART);
        let tap_label = b.label("Claude tap file");
        let tap = b.edit(ID_TAP, 0);
        let tap_browse = b.button("Browse\u{2026}", ID_TAP_BROWSE);
        let save = b.button("Save", ID_SAVE);
        let message = b.label_with("", win::SS_LEFT, ID_MESSAGE);
        let paths = b.hint("");
        win::send(port, win::EM_SETLIMITTEXT, 5, 0);
        Self {
            controls,
            owner,
            name_label,
            name,
            port_label,
            port,
            adb_label,
            adb,
            adb_browse,
            modules_label,
            media,
            system,
            usb,
            autostart,
            tap_label,
            tap,
            tap_browse,
            save,
            message,
            paths,
        }
    }

    pub fn show(&self, visible: bool) {
        show_all(&self.controls, visible);
    }

    pub fn layout(&self, area: Rect, dpi: u32) {
        let s = |v| win::scale(v, dpi);
        let width = area.w.min(s(640));
        let mut form = Form {
            x: area.x,
            y: area.y,
            label_w: s(120),
            field_w: width - s(120),
            row_h: s(26),
            gap: s(10),
            dpi,
        };
        form.row(self.name_label, self.name);
        let port_y = form.y;
        form.row(self.port_label, self.port);
        win::place(self.port, Rect::new(area.x + s(120), port_y, s(90), s(26)));
        form.row_with_button(self.adb_label, self.adb, self.adb_browse);
        form.row_with_button(self.tap_label, self.tap, self.tap_browse);
        let modules_y = form.y;
        win::place(
            self.modules_label,
            Rect::new(area.x, modules_y + s(3), s(120), s(18)),
        );
        for check in [self.media, self.system, self.usb, self.autostart] {
            form.field_only(check, s(22));
        }
        form.skip(s(6));
        let save_y = form.y;
        win::place(self.save, Rect::new(area.x + s(120), save_y, s(110), s(30)));
        win::place(
            self.message,
            Rect::new(area.x + s(240), save_y, width - s(240), s(40)),
        );
        win::place(self.paths, Rect::new(area.x, save_y + s(52), width, s(64)));
    }

    /// Shows `config` in the form.
    pub fn load(&self, config: &Config, autostart: bool, config_path: &std::path::Path) {
        win::set_text(self.name, &config.name);
        win::set_text(self.port, &config.port.to_string());
        win::set_text(self.adb, &config.adb);
        win::set_checked(self.media, config.modules.media);
        win::set_checked(self.system, config.modules.system);
        win::set_checked(self.usb, config.adb_enabled);
        win::set_checked(self.autostart, autostart);
        let tap = config
            .claude_tap_file
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        win::set_text(self.tap, &tap);
        win::set_text(
            self.paths,
            &format!(
                "Config file: {}\r\nData folder: {}\r\nSaving restarts the helper; connected phones \
                 reconnect by themselves.",
                config_path.display(),
                config.data_dir.display()
            ),
        );
    }

    /// Updates only the check boxes the tray menu can change.
    pub fn sync_toggles(&self, usb: bool, autostart: bool) {
        win::set_checked(self.usb, usb);
        win::set_checked(self.autostart, autostart);
    }

    pub fn set_message(&self, text: &str) {
        win::set_text(self.message, text);
    }

    pub fn values(&self) -> FormValues {
        FormValues {
            name: win::get_text(self.name),
            port: win::get_text(self.port),
            adb: win::get_text(self.adb),
            media: win::is_checked(self.media),
            system: win::is_checked(self.system),
            usb: win::is_checked(self.usb),
            tap: win::get_text(self.tap),
        }
    }

    pub fn autostart_checked(&self) -> bool {
        win::is_checked(self.autostart)
    }

    /// Returns true when handled; `save` is set when Save was clicked.
    pub fn on_command(&mut self, id: u16, save: &mut bool) -> bool {
        match id {
            ID_SAVE => *save = true,
            ID_ADB_BROWSE => self.browse(
                self.adb,
                "Find adb.exe",
                &[("adb.exe", "adb.exe"), ("Programs", "*.exe")],
            ),
            ID_TAP_BROWSE => self.browse(
                self.tap,
                "Choose the Claude status-line tap file",
                &[("JSON files", "*.json"), ("All files", "*.*")],
            ),
            ID_NAME | ID_PORT | ID_ADB | ID_MEDIA | ID_SYSTEM | ID_USB | ID_AUTOSTART | ID_TAP
            | ID_MESSAGE => {}
            _ => return false,
        }
        true
    }

    fn browse(
        &self,
        field: HWND,
        title: &'static str,
        filter: &'static [(&'static str, &'static str)],
    ) {
        let owner = self.owner;
        let current = win::get_text(field);
        // The Open dialog is modal: run it after the handler releases the app state.
        defer(move || {
            if let Some(path) = win::browse_file(owner, title, filter, &current) {
                win::set_text(field, &path.display().to_string());
                with_app(|app| app.main.settings.set_message(""));
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn values() -> FormValues {
        FormValues {
            name: " Desk PC ".to_string(),
            port: "47802".to_string(),
            adb: "".to_string(),
            media: true,
            system: false,
            usb: false,
            tap: "C:\\tap.json".to_string(),
        }
    }

    #[test]
    fn form_applies_and_validates() {
        let base = Config::with_defaults(PathBuf::from("C:\\data"));
        let config = apply_form(&base, &values()).unwrap();
        assert_eq!(config.name, "Desk PC");
        assert_eq!(config.port, 47802);
        assert_eq!(config.adb, "adb");
        assert!(!config.modules.system && config.modules.media);
        assert!(!config.adb_enabled);
        assert_eq!(config.claude_tap_file, Some(PathBuf::from("C:\\tap.json")));
        assert_eq!(config.data_dir, base.data_dir);

        let mut bad = values();
        bad.port = "0".to_string();
        assert!(apply_form(&base, &bad).is_err());
        bad.port = "70000".to_string();
        assert!(apply_form(&base, &bad).is_err());
        let mut empty_name = values();
        empty_name.name = "  ".to_string();
        assert!(apply_form(&base, &empty_name).is_err());
    }
}
