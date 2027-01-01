//! The notification-area icon and its right-click menu.

#![allow(unsafe_code)]

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HICON, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, PostMessageW, SetForegroundWindow, SetMenuDefaultItem,
    TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::PCWSTR;

use super::win::wide;

const ICON_ID: u32 = 1;

/// Menu command ids.
pub mod cmd {
    pub const OPEN: u32 = 100;
    pub const PAIR: u32 = 101;
    pub const SEND: u32 = 102;
    pub const USB: u32 = 103;
    pub const STATUS: u32 = 104;
    pub const PAUSE: u32 = 105;
    pub const AUTOSTART: u32 = 106;
    pub const SETTINGS: u32 = 107;
    pub const LOGS: u32 = 108;
    pub const CONFIG: u32 = 109;
    pub const EXIT: u32 = 110;
    pub const SECRETS: u32 = 111;
}

/// What the menu's check items and status line show.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuState {
    pub usb: bool,
    pub phone_connected: bool,
    pub paused: bool,
    pub autostart: bool,
}

/// Tooltip text, cut to the 127 characters the shell allows.
pub fn tooltip(connected_phones: usize, usb_ok: bool, paused: bool) -> String {
    let phones = if connected_phones == 1 {
        "1 phone".to_string()
    } else {
        format!("{connected_phones} phones")
    };
    let usb = if usb_ok { "ok" } else { "off" };
    let mut text = format!("Glance Helper \u{2013} {phones} \u{00B7} USB {usb}");
    if paused {
        text.push_str(" \u{00B7} paused");
    }
    text.chars().take(127).collect()
}

fn data(hwnd: HWND, callback: u32, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: callback,
        hIcon: icon,
        ..Default::default()
    };
    for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *slot = unit;
    }
    data
}

/// Adds the icon (version 4 callbacks). Returns false if the shell refused.
pub fn add(hwnd: HWND, callback: u32, icon: HICON, tip: &str) -> bool {
    let mut data = data(hwnd, callback, icon, tip);
    // SAFETY: `data` is a fully initialised NOTIFYICONDATAW on the stack with its size set.
    unsafe {
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
    true
}

/// Updates the tooltip.
pub fn update(hwnd: HWND, callback: u32, icon: HICON, tip: &str) {
    let data = data(hwnd, callback, icon, tip);
    // SAFETY: as in `add`.
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

pub fn remove(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    };
    // SAFETY: as in `add`; only the window and id identify the icon.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

/// Shows the menu at `at` (screen coordinates) and returns the chosen command (0 for none).
/// Runs a modal loop: call it with the app state not borrowed.
pub fn show_menu(hwnd: HWND, at: POINT, state: MenuState) -> u32 {
    let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    let phone = if state.phone_connected {
        "Phone: connected via USB"
    } else {
        "Phone: not connected"
    };
    let items: [(
        u32,
        &str,
        windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    ); 15] = [
        (cmd::OPEN, "Open Glance Helper", MF_STRING),
        (cmd::PAIR, "Pair a phone\u{2026}", MF_STRING),
        (cmd::SEND, "Send a calendar\u{2026}", MF_STRING),
        (cmd::SECRETS, "Stored secrets\u{2026}", MF_STRING),
        (0, "", MF_SEPARATOR),
        (cmd::USB, "USB (adb reverse)", MF_STRING | check(state.usb)),
        (cmd::STATUS, phone, MF_STRING | MF_GRAYED),
        (cmd::PAUSE, "Pause sharing", MF_STRING | check(state.paused)),
        (
            cmd::AUTOSTART,
            "Start with Windows",
            MF_STRING | check(state.autostart),
        ),
        (0, "", MF_SEPARATOR),
        (cmd::SETTINGS, "Settings\u{2026}", MF_STRING),
        (cmd::LOGS, "Open logs", MF_STRING),
        (cmd::CONFIG, "Open config folder", MF_STRING),
        (0, "", MF_SEPARATOR),
        (cmd::EXIT, "Exit", MF_STRING),
    ];
    // SAFETY: the menu is created, filled with strings that outlive each AppendMenuW call,
    // shown, and destroyed here. SetForegroundWindow before and WM_NULL after are the documented
    // way to make a notification-icon menu close when the user clicks elsewhere.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        for (id, text, flags) in items {
            let label = wide(text);
            let text = if flags.contains(MF_SEPARATOR) {
                PCWSTR::null()
            } else {
                PCWSTR(label.as_ptr())
            };
            let _ = AppendMenuW(menu, flags, id as usize, text);
        }
        let _ = SetMenuDefaultItem(menu, cmd::OPEN, 0);
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            at.x,
            at.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);
        chosen.0 as u32
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_text() {
        assert_eq!(
            tooltip(0, false, false),
            "Glance Helper \u{2013} 0 phones \u{00B7} USB off"
        );
        assert_eq!(
            tooltip(1, true, false),
            "Glance Helper \u{2013} 1 phone \u{00B7} USB ok"
        );
        assert_eq!(
            tooltip(2, true, true),
            "Glance Helper \u{2013} 2 phones \u{00B7} USB ok \u{00B7} paused"
        );
    }
}
