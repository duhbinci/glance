//! The main window: a tab strip (Devices, Pair, Send secret, Settings, Logs, Stored secrets),
//! the selected page below it, and a status line at the bottom. Closing it only hides it.

#![allow(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Controls::{TCIF_TEXT, TCITEMW};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_OVERLAPPEDWINDOW, WS_TABSTOP,
    WS_VISIBLE,
};
use windows::core::PWSTR;

use super::devices::DevicesPage;
use super::logs::LogsPage;
use super::pair::PairPage;
use super::send_secret::SendSecretPage;
use super::settings::SettingsPage;
use super::stored_secrets::SecretsPage;
use super::theme::{self, Theme};
use super::win::{self, Font, Rect, wide};

pub const MAIN_CLASS: &str = "GlanceHelper.MainWindow";
const ID_TABS: u16 = 10;
const ID_STATUS: u16 = 11;

const TCM_GETCURSEL: u32 = 0x130B;
const TCM_SETCURSEL: u32 = 0x130C;
const TCM_ADJUSTRECT: u32 = 0x1328;
const TCM_INSERTITEMW: u32 = 0x133E;
pub const TCN_SELCHANGE: i32 = -551;

/// Tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Devices = 0,
    Pair = 1,
    Send = 2,
    Settings = 3,
    Logs = 4,
    Secrets = 5,
}

impl Tab {
    const ALL: [Tab; 6] = [
        Tab::Devices,
        Tab::Pair,
        Tab::Send,
        Tab::Settings,
        Tab::Logs,
        Tab::Secrets,
    ];

    fn title(self) -> &'static str {
        match self {
            Tab::Devices => "Devices",
            Tab::Pair => "Pair",
            Tab::Send => "Send secret",
            Tab::Settings => "Settings",
            Tab::Logs => "Logs",
            Tab::Secrets => "Stored secrets",
        }
    }

    fn from_index(index: isize) -> Tab {
        Tab::ALL
            .get(usize::try_from(index).unwrap_or(0))
            .copied()
            .unwrap_or(Tab::Devices)
    }
}

/// The bottom status line: listen address, adb state, sharing state, and the last error.
pub fn status_text(
    listen: Option<SocketAddr>,
    paused: bool,
    adb_enabled: bool,
    adb_devices: &[(String, bool)],
    adb_error: Option<&str>,
    last_error: Option<&str>,
) -> String {
    let listening = match (paused, listen) {
        (true, _) => "Not listening".to_string(),
        (false, Some(address)) => format!("Listening on {address}"),
        (false, None) => "Not running".to_string(),
    };
    let adb = if !adb_enabled || paused {
        "adb: off".to_string()
    } else if let Some(error) = adb_error {
        format!("adb: {error}")
    } else {
        let reversed = adb_devices.iter().filter(|(_, reversed)| *reversed).count();
        match (adb_devices.len(), reversed) {
            (0, _) => "adb: no phone on USB".to_string(),
            (_, 1) => "adb: 1 phone forwarded".to_string(),
            (_, count) => format!("adb: {count} phones forwarded"),
        }
    };
    let sharing = if paused {
        "Sharing paused"
    } else {
        "Sharing on"
    };
    let mut text = format!("{listening}   \u{00B7}   {adb}   \u{00B7}   {sharing}");
    if let Some(error) = last_error {
        text.push_str(&format!("   \u{00B7}   {error}"));
    }
    text
}

pub struct MainWindow {
    pub hwnd: HWND,
    tabs: HWND,
    status: HWND,
    pub devices: DevicesPage,
    pub pair: PairPage,
    pub send: SendSecretPage,
    pub settings: SettingsPage,
    pub logs: LogsPage,
    pub secrets: SecretsPage,
    current: Tab,
    dpi: u32,
    centered: bool,
    font: Font,
    code_font: Font,
    mono_font: Font,
}

impl MainWindow {
    /// Creates the window hidden, with every page.
    pub fn create(theme: Theme, log_folder: PathBuf) -> Option<Self> {
        let hwnd = win::create(
            0,
            MAIN_CLASS,
            "Glance Helper",
            WS_OVERLAPPEDWINDOW.0 | WS_CLIPCHILDREN.0,
            Rect {
                x: CW_USEDEFAULT,
                y: CW_USEDEFAULT,
                w: 960,
                h: 640,
            },
            None,
            0,
        );
        if hwnd.is_invalid() {
            return None;
        }
        theme::apply_title_bar(hwnd, theme.dark);
        let tabs = win::create(
            0,
            "SysTabControl32",
            "",
            WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | WS_CLIPSIBLINGS.0,
            Rect::default(),
            Some(hwnd),
            ID_TABS,
        );
        for (index, tab) in Tab::ALL.iter().enumerate() {
            let mut title = wide(tab.title());
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: PWSTR(title.as_mut_ptr()),
                ..Default::default()
            };
            win::send(
                tabs,
                TCM_INSERTITEMW,
                index,
                &item as *const TCITEMW as isize,
            );
        }
        let status = win::create(
            0,
            "STATIC",
            "",
            WS_CHILD.0
                | WS_VISIBLE.0
                | win::SS_LEFT
                | win::SS_NOPREFIX
                | win::SS_CENTERIMAGE
                | win::SS_ENDELLIPSIS,
            Rect::default(),
            Some(hwnd),
            ID_STATUS,
        );
        let dpi = win::dpi(hwnd);
        let mut window = Self {
            hwnd,
            tabs,
            status,
            devices: DevicesPage::create(hwnd, theme),
            pair: PairPage::create(hwnd, theme),
            send: SendSecretPage::create(hwnd, theme),
            settings: SettingsPage::create(hwnd, theme),
            secrets: SecretsPage::create(hwnd, theme, log_folder.clone()),
            logs: LogsPage::create(hwnd, theme, log_folder),
            current: Tab::Devices,
            dpi,
            centered: false,
            font: Font::new("Segoe UI", 9, 400, dpi),
            code_font: Font::new("Segoe UI Semibold", 26, 600, dpi),
            mono_font: Font::new("Consolas", 9, 400, dpi),
        };
        window.apply_fonts();
        window.select(Tab::Devices);
        Some(window)
    }

    fn apply_fonts(&self) {
        win::set_font_children(self.hwnd, &self.font);
        self.pair.set_code_font(&self.code_font);
        self.logs.set_font(&self.mono_font);
    }

    /// Recreates the fonts for a new DPI and lays out again.
    pub fn dpi_changed(&mut self, dpi: u32) {
        self.dpi = dpi;
        let font = Font::new("Segoe UI", 9, 400, dpi);
        let code_font = Font::new("Segoe UI Semibold", 26, 600, dpi);
        let mono_font = Font::new("Consolas", 9, 400, dpi);
        // Hand the controls the new fonts before the old ones are deleted.
        win::set_font_children(self.hwnd, &font);
        self.pair.set_code_font(&code_font);
        self.logs.set_font(&mono_font);
        self.font = font;
        self.code_font = code_font;
        self.mono_font = mono_font;
        self.layout();
    }

    /// Positions the window centred on its monitor at 960×640 (scaled), the first time only.
    pub fn center_once(&mut self) {
        if self.centered {
            return;
        }
        self.centered = true;
        let dpi = win::dpi(self.hwnd);
        let area = win::work_area(self.hwnd);
        let w = win::scale(960, dpi).min(area.w);
        let h = win::scale(640, dpi).min(area.h);
        win::place(
            self.hwnd,
            Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h),
        );
        if dpi != self.dpi {
            self.dpi_changed(dpi);
        }
    }

    /// Shows the page for `tab` and hides the others.
    pub fn select(&mut self, tab: Tab) {
        self.current = tab;
        win::send(self.tabs, TCM_SETCURSEL, tab as usize, 0);
        self.devices.show(tab == Tab::Devices);
        self.pair.show(tab == Tab::Pair);
        self.send.show(tab == Tab::Send);
        self.settings.show(tab == Tab::Settings);
        self.logs.show(tab == Tab::Logs);
        self.secrets.show(tab == Tab::Secrets);
        self.layout();
        win::invalidate(self.hwnd, None);
    }

    /// The user clicked a tab.
    pub fn tab_clicked(&mut self) {
        let index = win::send(self.tabs, TCM_GETCURSEL, 0, 0);
        self.select(Tab::from_index(index));
    }

    pub fn is_tabs(&self, hwnd: HWND) -> bool {
        hwnd == self.tabs
    }

    pub fn set_status(&self, text: &str) {
        win::set_text(self.status, text);
    }

    pub fn layout(&mut self) {
        let dpi = self.dpi;
        let s = |v| win::scale(v, dpi);
        let client = win::client_rect(self.hwnd);
        if client.w <= 0 || client.h <= 0 {
            return;
        }
        let margin = s(10);
        let status_h = s(24);
        // The tab control is only a strip; pages sit below it on the window background.
        let mut probe = RECT {
            left: 0,
            top: 0,
            right: client.w - 2 * margin,
            bottom: s(200),
        };
        win::send(
            self.tabs,
            TCM_ADJUSTRECT,
            0,
            &mut probe as *mut RECT as isize,
        );
        let strip_h = probe.top.clamp(s(20), s(48));
        win::place(
            self.tabs,
            Rect::new(margin, margin, client.w - 2 * margin, strip_h),
        );
        win::place(
            self.status,
            Rect::new(
                margin,
                client.h - status_h - s(2),
                client.w - 2 * margin,
                status_h,
            ),
        );
        let top = margin + strip_h + s(12);
        let area = Rect::new(
            margin + s(4),
            top,
            client.w - 2 * margin - s(8),
            client.h - status_h - s(10) - top,
        );
        match self.current {
            Tab::Devices => self.devices.layout(area, dpi),
            Tab::Pair => self.pair.layout(area, dpi),
            Tab::Send => self.send.layout(area, dpi),
            Tab::Settings => self.settings.layout(area, dpi),
            Tab::Logs => self.logs.layout(area, dpi),
            Tab::Secrets => self.secrets.layout(area, dpi),
        }
    }

    pub fn min_size(&self) -> (i32, i32) {
        (win::scale(760, self.dpi), win::scale(520, self.dpi))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn status_line_reports_state() {
        let listen: SocketAddr = "127.0.0.1:47801".parse().unwrap();
        let text = status_text(
            Some(listen),
            false,
            true,
            &[("A1".into(), true)],
            None,
            None,
        );
        assert_eq!(
            text,
            "Listening on 127.0.0.1:47801   \u{00B7}   adb: 1 phone forwarded   \u{00B7}   Sharing on"
        );
        let paused = status_text(Some(listen), true, true, &[], None, Some("boom"));
        assert!(paused.starts_with("Not listening"));
        assert!(paused.contains("adb: off") && paused.contains("Sharing paused"));
        assert!(paused.ends_with("boom"));
        let missing = status_text(Some(listen), false, true, &[], Some("adb not found"), None);
        assert!(missing.contains("adb: adb not found"));
    }
}
