//! Thin, safe wrappers around the Win32 calls the tray UI uses.
//!
//! Every `unsafe` block here is one Win32 call (or a few on the same handles) whose arguments are
//! owned by the wrapper for the duration of the call: null-terminated UTF-16 buffers that outlive
//! the call, handles the caller got from Win32, and plain-data structs on the stack.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    COLORREF, GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DeleteObject,
    FF_DONTCARE, GetMonitorInfoW, HBRUSH, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromWindow, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, EnumChildWindows, GetClientRect, GetWindowTextLengthW, GetWindowTextW, HMENU,
    IDYES, IsWindowVisible, KillTimer, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO,
    MESSAGEBOX_STYLE, MessageBoxW, PostMessageW, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE,
    SWP_NOZORDER, SendMessageW, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT,
};
use windows::core::{BOOL, PCWSTR, PWSTR};
use zeroize::{Zeroize, Zeroizing};

// Control styles, as plain numbers (the `windows` crate spreads them over several typed enums).
pub const BS_PUSHBUTTON: u32 = 0x0;
pub const BS_AUTOCHECKBOX: u32 = 0x3;
pub const ES_MULTILINE: u32 = 0x4;
pub const ES_PASSWORD: u32 = 0x20;
pub const ES_AUTOVSCROLL: u32 = 0x40;
pub const ES_AUTOHSCROLL: u32 = 0x80;
pub const ES_READONLY: u32 = 0x800;
pub const ES_NUMBER: u32 = 0x2000;
pub const SS_LEFT: u32 = 0x0;
pub const SS_NOPREFIX: u32 = 0x80;
pub const SS_CENTERIMAGE: u32 = 0x200;
pub const SS_ENDELLIPSIS: u32 = 0x4000;
pub const CBS_DROPDOWNLIST: u32 = 0x3;
pub const LVS_REPORT: u32 = 0x1;
pub const LVS_SINGLESEL: u32 = 0x4;
pub const LVS_SHOWSELALWAYS: u32 = 0x8;
pub const LVS_EDITLABELS: u32 = 0x200;
pub const LVS_NOSORTHEADER: u32 = 0x8000;

// Messages.
pub const BM_GETCHECK: u32 = 0x00F0;
pub const BM_SETCHECK: u32 = 0x00F1;
pub const EM_SETSEL: u32 = 0x00B1;
pub const EM_REPLACESEL: u32 = 0x00C2;
pub const EM_SETLIMITTEXT: u32 = 0x00C5;
pub const EM_SETPASSWORDCHAR: u32 = 0x00CC;
pub const CB_ADDSTRING: u32 = 0x0143;
pub const CB_GETCURSEL: u32 = 0x0147;
pub const CB_RESETCONTENT: u32 = 0x014B;
pub const CB_SETCURSEL: u32 = 0x014E;
pub const CB_GETCOUNT: u32 = 0x0146;

// Notification codes (WM_COMMAND high word).
pub const BN_CLICKED: u32 = 0;
pub const CBN_SELCHANGE: u32 = 1;

/// The id of a child control, as given to [`create`].
pub type ControlId = u16;

/// Plain rectangle in client pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            x,
            y,
            w: w.max(0),
            h: h.max(0),
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn to_win(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }

    pub fn from_win(rect: RECT) -> Self {
        Self::new(
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        )
    }
}

/// Null-terminated UTF-16 copy of `text`.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Scales a length in 96-DPI pixels to `dpi`.
pub fn scale(value: i32, dpi: u32) -> i32 {
    let dpi = i64::from(dpi.max(96));
    i32::try_from((i64::from(value) * dpi + 48) / 96).unwrap_or(value)
}

/// This executable's module handle.
pub fn instance() -> HINSTANCE {
    // SAFETY: a null module name asks for the running executable; no pointers are passed.
    unsafe { GetModuleHandleW(PCWSTR::null()) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default()
}

/// Creates a window or child control. Returns a null handle on failure.
#[allow(clippy::too_many_arguments)]
pub fn create(
    ex_style: u32,
    class: &str,
    text: &str,
    style: u32,
    rect: Rect,
    parent: Option<HWND>,
    id: ControlId,
) -> HWND {
    let class = wide(class);
    let text = wide(text);
    let menu = (id != 0).then(|| HMENU(usize::from(id) as *mut c_void));
    // SAFETY: both strings are null-terminated and live until the call returns; the parent is a
    // window handle from Win32 (or none) and a child id is passed in the menu slot as Win32 wants.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(ex_style),
            PCWSTR(class.as_ptr()),
            PCWSTR(text.as_ptr()),
            WINDOW_STYLE(style),
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            parent,
            menu,
            Some(instance()),
            None,
        )
    }
    .unwrap_or_default()
}

/// `SendMessageW` with plain numbers.
pub fn send(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: callers only pass messages whose lparam is a number or a pointer to data that lives
    // across this synchronous call.
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

/// `PostMessageW` with plain numbers; the window handle is a raw value so it can cross threads.
pub fn post_raw(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> bool {
    // SAFETY: posting copies two integers into the target thread's queue; an invalid handle only
    // makes the call fail.
    unsafe {
        PostMessageW(
            Some(HWND(hwnd as *mut c_void)),
            msg,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok()
}

/// `PostMessageW` to a window on this thread.
pub fn post(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> bool {
    post_raw(hwnd.0 as isize, msg, wparam, lparam)
}

pub fn set_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    // SAFETY: the null-terminated buffer outlives the call.
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(text.as_ptr())) };
}

/// Reads a window's text into a buffer that is wiped afterwards.
fn read_text(hwnd: HWND) -> Zeroizing<Vec<u16>> {
    // SAFETY: plain query on a window handle.
    let len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let mut buffer = Zeroizing::new(vec![0u16; len + 1]);
    // SAFETY: the buffer is writable and its length is passed through the slice.
    let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) }.max(0) as usize;
    buffer.truncate(copied.min(len));
    buffer
}

pub fn get_text(hwnd: HWND) -> String {
    String::from_utf16_lossy(&read_text(hwnd))
}

/// Reads a secret field. The UTF-16 copy is wiped; the result wipes itself on drop.
pub fn get_secret_text(hwnd: HWND) -> Zeroizing<String> {
    let units = read_text(hwnd);
    let mut out = Zeroizing::new(String::with_capacity(units.len() * 3));
    for decoded in char::decode_utf16(units.iter().copied()) {
        out.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    out
}

/// Clears a secret field: overwrites the control's text with filler first, so the control's own
/// buffer (which it usually reuses) no longer holds the value, then empties it.
pub fn clear_secret_field(hwnd: HWND) {
    let mut filler = "x".repeat(read_text(hwnd).len());
    set_text(hwnd, &filler);
    filler.zeroize();
    set_text(hwnd, "");
}

pub fn show(hwnd: HWND, visible: bool) {
    // SAFETY: plain call on a window handle.
    let _ = unsafe { ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE }) };
}

pub fn is_visible(hwnd: HWND) -> bool {
    // SAFETY: plain query on a window handle.
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}

pub fn enable(hwnd: HWND, enabled: bool) {
    // SAFETY: plain call on a window handle.
    let _ = unsafe { EnableWindow(hwnd, enabled) };
}

pub fn focus(hwnd: HWND) {
    // SAFETY: plain call on a window handle.
    let _ = unsafe { SetFocus(Some(hwnd)) };
}

pub fn is_checked(hwnd: HWND) -> bool {
    send(hwnd, BM_GETCHECK, 0, 0) == 1
}

pub fn set_checked(hwnd: HWND, checked: bool) {
    send(hwnd, BM_SETCHECK, usize::from(checked), 0);
}

pub fn place(hwnd: HWND, rect: Rect) {
    // SAFETY: plain call on a window handle.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

pub fn client_rect(hwnd: HWND) -> Rect {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a writable RECT on the stack.
    let _ = unsafe { GetClientRect(hwnd, &mut rect) };
    Rect::from_win(rect)
}

/// The work area (screen minus taskbar) of the monitor the window is on.
pub fn work_area(hwnd: HWND) -> Rect {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: MonitorFromWindow always returns a monitor with DEFAULTTONEAREST; `info` is a
    // writable struct with its size set.
    let _ =
        unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) };
    Rect::from_win(info.rcWork)
}

pub fn dpi(hwnd: HWND) -> u32 {
    // SAFETY: plain query on a window handle; 0 means an invalid window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 96 } else { dpi }
}

pub fn invalidate(hwnd: HWND, rect: Option<Rect>) {
    let rect = rect.map(Rect::to_win);
    // SAFETY: the optional RECT lives on the stack across the call.
    let _ = unsafe { InvalidateRect(Some(hwnd), rect.as_ref().map(|r| r as *const RECT), true) };
}

pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: a window timer without a callback; it posts WM_TIMER to `hwnd`.
    unsafe { SetTimer(Some(hwnd), id, ms, None) };
}

pub fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: plain call; a timer that does not exist only makes it fail.
    let _ = unsafe { KillTimer(Some(hwnd), id) };
}

/// A GDI font. Deleted on drop.
pub struct Font(pub HFONT);

impl Font {
    /// `points` at `dpi`, with a CSS-like weight (400 normal, 600 semibold).
    pub fn new(face: &str, points: i32, weight: i32, dpi: u32) -> Self {
        let face = wide(face);
        let height = -((points * dpi as i32 + 36) / 72);
        // SAFETY: the face name is a null-terminated buffer that outlives the call.
        let font = unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                FF_DONTCARE.0 as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        Self(font)
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the font was created by CreateFontW and is no longer selected anywhere
            // once its owner drops it (controls get the replacement font first).
            let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
        }
    }
}

pub fn set_font(hwnd: HWND, font: &Font) {
    send(hwnd, WM_SETFONT, font.0.0 as usize, 1);
}

/// Sends WM_SETFONT to every child of `parent`.
pub fn set_font_children(parent: HWND, font: &Font) {
    unsafe extern "system" fn apply(child: HWND, font: LPARAM) -> BOOL {
        // SAFETY: called by EnumChildWindows with a live child and the font handle we passed.
        unsafe {
            SendMessageW(
                child,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            )
        };
        BOOL(1)
    }
    // SAFETY: the callback only sends WM_SETFONT; the font outlives the enumeration.
    let _ = unsafe { EnumChildWindows(Some(parent), Some(apply), LPARAM(font.0.0 as isize)) };
}

/// Applies a visual-style class ("DarkMode_Explorer", "" to turn styles off, ...).
pub fn set_theme(hwnd: HWND, app_name: Option<&str>) {
    let name = app_name.map(wide);
    let empty = wide("");
    let pointer = |value: &Option<Vec<u16>>| match value {
        Some(text) => PCWSTR(text.as_ptr()),
        None => PCWSTR(empty.as_ptr()),
    };
    // SAFETY: both strings are null-terminated buffers that outlive the call.
    let _ = unsafe { SetWindowTheme(hwnd, pointer(&name), pointer(&None)) };
}

/// Restores the default theme on a control (undoes `set_theme`).
pub fn reset_theme(hwnd: HWND) {
    // SAFETY: null strings ask for the default theme.
    let _ = unsafe { SetWindowTheme(hwnd, PCWSTR::null(), PCWSTR::null()) };
}

pub fn message_box(owner: Option<HWND>, text: &str, caption: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let text = wide(text);
    let caption = wide(caption);
    // SAFETY: both strings are null-terminated buffers that outlive the (modal) call.
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR(text.as_ptr()),
            PCWSTR(caption.as_ptr()),
            style,
        )
    }
    .0
}

pub fn error_box(owner: Option<HWND>, text: &str) {
    message_box(owner, text, "Glance Helper", MB_OK | MB_ICONERROR);
}

/// Yes/No question; true for Yes.
pub fn confirm(owner: Option<HWND>, text: &str, caption: &str) -> bool {
    message_box(owner, text, caption, MB_YESNO | MB_ICONWARNING) == IDYES.0
}

/// Opens a folder or file with its default handler (Explorer for folders).
pub fn open_path(path: &Path) {
    let path = wide(&path.to_string_lossy());
    let verb = wide("open");
    // SAFETY: the strings are null-terminated buffers that outlive the call.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
}

/// Puts text on the clipboard. Returns false when the clipboard is busy.
pub fn copy_to_clipboard(owner: HWND, text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let units = wide(text);
    let bytes = units.len() * 2;
    // SAFETY: open/empty/set/close is the documented sequence. The global block is allocated
    // with the exact size, filled through its locked pointer, and handed to the clipboard (which
    // then owns it); it is freed here only when SetClipboardData fails.
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let target = GlobalLock(memory) as *mut u16;
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
                let _ = GlobalUnlock(memory);
                ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0))).is_ok();
            }
            if !ok {
                let _ = GlobalFree(Some(memory));
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

/// Shows the Open dialog. `filter` pairs are (label, pattern). None when cancelled.
pub fn browse_file(
    owner: HWND,
    title: &str,
    filter: &[(&str, &str)],
    current: &str,
) -> Option<PathBuf> {
    let mut filter_units: Vec<u16> = Vec::new();
    for (label, pattern) in filter {
        filter_units.extend(label.encode_utf16());
        filter_units.push(0);
        filter_units.extend(pattern.encode_utf16());
        filter_units.push(0);
    }
    filter_units.push(0);
    let title = wide(title);
    let mut file = vec![0u16; 1024];
    for (slot, unit) in file.iter_mut().zip(current.encode_utf16().take(1000)) {
        *slot = unit;
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter_units.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: every pointer in `dialog` refers to a buffer owned by this function that outlives
    // the modal call; the file buffer's length is given in nMaxFile.
    let picked = unsafe { GetOpenFileNameW(&mut dialog) }.as_bool();
    if !picked {
        return None;
    }
    let end = file
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(file.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file[..end])))
}

/// A COLORREF from RGB.
pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// Deletes a brush created with CreateSolidBrush.
pub fn delete_brush(brush: HBRUSH) {
    if !brush.is_invalid() {
        // SAFETY: the brush was created by this program and is not selected into a DC.
        let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
    }
}

// ---- Combo boxes ----

pub fn combo_reset(hwnd: HWND) {
    send(hwnd, CB_RESETCONTENT, 0, 0);
}

pub fn combo_add(hwnd: HWND, text: &str) {
    let text = wide(text);
    send(hwnd, CB_ADDSTRING, 0, text.as_ptr() as isize);
}

pub fn combo_selected(hwnd: HWND) -> Option<usize> {
    usize::try_from(send(hwnd, CB_GETCURSEL, 0, 0)).ok()
}

pub fn combo_select(hwnd: HWND, index: usize) {
    let count = usize::try_from(send(hwnd, CB_GETCOUNT, 0, 0)).unwrap_or(0);
    if index < count {
        send(hwnd, CB_SETCURSEL, index, 0);
    }
}

// ---- Edit controls ----

/// Appends text at the end of an edit control and scrolls to it.
pub fn edit_append(hwnd: HWND, text: &str) {
    let text = wide(text);
    send(hwnd, EM_SETSEL, usize::MAX >> 1, -1);
    send(hwnd, EM_REPLACESEL, 0, text.as_ptr() as isize);
}

/// Shows or masks a password edit's text.
pub fn edit_set_masked(hwnd: HWND, masked: bool) {
    send(hwnd, EM_SETPASSWORDCHAR, if masked { 0x25CF } else { 0 }, 0);
    invalidate(hwnd, None);
}
