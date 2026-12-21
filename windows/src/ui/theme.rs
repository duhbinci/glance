//! Light or dark colours, following the system "apps use light theme" setting.
//!
//! The brushes live in a thread-local so `WM_CTLCOLOR*` and `WM_ERASEBKGND` can be answered
//! without touching the app state (those messages can arrive while the state is borrowed).

#![allow(unsafe_code)]

use std::cell::Cell;

use windows::Win32::Foundation::{COLORREF, HWND, LRESULT};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    COLOR_WINDOW, COLOR_WINDOWTEXT, CreateSolidBrush, GetSysColor, HBRUSH, HDC, SetBkColor,
    SetTextColor,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{BOOL, w};

use super::win::{self, rgb};

/// The colours in use.
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub background: COLORREF,
    pub text: COLORREF,
    pub muted: COLORREF,
    pub field: COLORREF,
    pub background_brush: HBRUSH,
    pub field_brush: HBRUSH,
}

thread_local! {
    static THEME: Cell<Option<Theme>> = const { Cell::new(None) };
}

/// True when Windows is set to dark mode for apps.
pub fn system_prefers_dark() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` and `size` are writable locals; the key and value names are static
    // null-terminated strings.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

fn sys_color(index: windows::Win32::Graphics::Gdi::SYS_COLOR_INDEX) -> COLORREF {
    // SAFETY: plain query.
    COLORREF(unsafe { GetSysColor(index) })
}

fn brush(color: COLORREF) -> HBRUSH {
    // SAFETY: plain GDI allocation; the brush is kept for the life of the program.
    unsafe { CreateSolidBrush(color) }
}

/// Picks the colours once at startup (and again if the setting changes).
pub fn init() -> Theme {
    let dark = system_prefers_dark();
    if let Some(old) = THEME.with(Cell::get) {
        if old.dark == dark {
            return old;
        }
        win::delete_brush(old.background_brush);
        win::delete_brush(old.field_brush);
    }
    let theme = if dark {
        Theme {
            dark,
            background: rgb(32, 32, 32),
            text: rgb(232, 232, 232),
            muted: rgb(160, 160, 160),
            field: rgb(45, 45, 45),
            background_brush: brush(rgb(32, 32, 32)),
            field_brush: brush(rgb(45, 45, 45)),
        }
    } else {
        let background = sys_color(COLOR_WINDOW);
        Theme {
            dark,
            background,
            text: sys_color(COLOR_WINDOWTEXT),
            muted: rgb(96, 96, 96),
            field: background,
            background_brush: brush(background),
            field_brush: brush(background),
        }
    };
    THEME.with(|cell| cell.set(Some(theme)));
    theme
}

pub fn current() -> Theme {
    THEME.with(Cell::get).unwrap_or_else(init)
}

/// Dark or light title bar for a top-level window.
pub fn apply_title_bar(hwnd: HWND, dark: bool) {
    let value = BOOL::from(dark);
    // SAFETY: the attribute value is a BOOL on the stack and its size is passed.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &value as *const BOOL as *const core::ffi::c_void,
            std::mem::size_of::<BOOL>() as u32,
        )
    };
}

/// What kind of control a handle is, for theming.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Button,
    Check,
    Edit,
    Combo,
    Other,
}

/// Applies the visual style for `kind` under `theme`.
pub fn apply_control(hwnd: HWND, kind: Kind, theme: &Theme) {
    match (kind, theme.dark) {
        (Kind::Button, true) => win::set_theme(hwnd, Some("DarkMode_Explorer")),
        // Themed check boxes ignore the text colour, so in dark mode they go unthemed.
        (Kind::Check, true) => win::set_theme(hwnd, None),
        (Kind::Edit | Kind::Combo, true) => win::set_theme(hwnd, Some("DarkMode_CFD")),
        (Kind::Other, _) => {}
        (_, false) => win::reset_theme(hwnd),
    }
}

fn colour_dc(hdc: HDC, text: COLORREF, background: COLORREF) {
    // SAFETY: the DC comes with the WM_CTLCOLOR* message and is valid during it.
    unsafe {
        SetTextColor(hdc, text);
        SetBkColor(hdc, background);
    }
}

/// Answers WM_CTLCOLORSTATIC / BTN (labels, check boxes, read-only edits, buttons).
pub fn ctl_color_static(hdc: usize, muted: bool) -> LRESULT {
    let theme = current();
    let text = if muted { theme.muted } else { theme.text };
    colour_dc(HDC(hdc as *mut core::ffi::c_void), text, theme.background);
    LRESULT(theme.background_brush.0 as isize)
}

/// Answers WM_CTLCOLOREDIT / LISTBOX; None in light mode (use the defaults).
pub fn ctl_color_field(hdc: usize) -> Option<LRESULT> {
    let theme = current();
    if !theme.dark {
        return None;
    }
    colour_dc(HDC(hdc as *mut core::ffi::c_void), theme.text, theme.field);
    Some(LRESULT(theme.field_brush.0 as isize))
}
