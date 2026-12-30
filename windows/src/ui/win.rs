//! Thin, safe wrappers around the Win32 calls the tray UI uses.
//!
//! Every `unsafe` block here is one Win32 call (or a few on the same handles) whose arguments are
//! owned by the wrapper for the duration of the call: null-terminated UTF-16 buffers that outlive
//! the call, handles the caller got from Win32, and plain-data structs on the stack.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, KillTimer, MB_ICONERROR, MB_OK, MessageBoxW, PostMessageW, SW_SHOWNORMAL,
    SetForegroundWindow, SetTimer, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{PCWSTR, PWSTR};

/// Null-terminated UTF-16 copy of `text`.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// This executable's module handle.
pub fn instance() -> HINSTANCE {
    // SAFETY: a null module name asks for the running executable; no pointers are passed.
    unsafe { GetModuleHandleW(PCWSTR::null()) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default()
}

/// Creates the hidden window that takes messages. Returns a null handle on failure.
pub fn create_hidden(class: &str, title: &str) -> HWND {
    let class = wide(class);
    let title = wide(title);
    // SAFETY: both strings are null-terminated and live until the call returns.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance()),
            None,
        )
    }
    .unwrap_or_default()
}

/// Brings a window of this program in front of the others.
pub fn to_front(hwnd: HWND) {
    // SAFETY: plain call; an invalid handle only makes it fail.
    let _ = unsafe { SetForegroundWindow(hwnd) };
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

pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: a window timer without a callback; it posts WM_TIMER to `hwnd`.
    unsafe { SetTimer(Some(hwnd), id, ms, None) };
}

pub fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: plain call; a timer that does not exist only makes it fail.
    let _ = unsafe { KillTimer(Some(hwnd), id) };
}

/// An error message with an OK button.
pub fn error_box(owner: Option<HWND>, text: &str) {
    let text = wide(text);
    let caption = wide("Glance Helper");
    // SAFETY: both strings are null-terminated buffers that outlive the (modal) call.
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR(text.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        )
    };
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
