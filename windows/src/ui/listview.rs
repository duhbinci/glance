//! Report-view ListView helpers (columns, rows, selection, label editing, colours).

#![allow(unsafe_code)]

use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::Controls::{
    LIST_VIEW_ITEM_FLAGS, LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_TEXT, LVITEMW, NMHDR,
    NMLVDISPINFOW,
};
use windows::core::PWSTR;

use super::win::{self, wide};

const LVM_SETBKCOLOR: u32 = 0x1001;
const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_DELETEALLITEMS: u32 = 0x1009;
const LVM_GETNEXTITEM: u32 = 0x100C;
const LVM_SETCOLUMNWIDTH: u32 = 0x101E;
const LVM_GETHEADER: u32 = 0x101F;
const LVM_SETTEXTCOLOR: u32 = 0x1024;
const LVM_SETTEXTBKCOLOR: u32 = 0x1026;
const LVM_SETITEMSTATE: u32 = 0x102B;
const LVM_SETEXTENDEDLISTVIEWSTYLE: u32 = 0x1036;
const LVM_INSERTITEMW: u32 = 0x104D;
const LVM_INSERTCOLUMNW: u32 = 0x1061;
const LVM_SETITEMTEXTW: u32 = 0x1074;
const LVM_EDITLABELW: u32 = 0x1076;
const LVNI_SELECTED: isize = 0x2;
const LVIS_SELECTED: u32 = 0x2;
const LVIS_FOCUSED: u32 = 0x1;
const LVS_EX_FULLROWSELECT: isize = 0x20;
const LVS_EX_DOUBLEBUFFER: isize = 0x10000;

pub const LVN_ITEMCHANGED: i32 = -101;
pub const LVN_ENDLABELEDITW: i32 = -176;
pub const NM_DBLCLK: i32 = -3;

/// Turns on full-row select and double buffering.
pub fn init(list: HWND) {
    let flags = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER;
    win::send(list, LVM_SETEXTENDEDLISTVIEWSTYLE, flags as usize, flags);
}

pub fn add_column(list: HWND, index: usize, title: &str, width: i32) {
    let mut title = wide(title);
    let column = LVCOLUMNW {
        mask: LVCF_TEXT | LVCF_WIDTH,
        cx: width,
        pszText: PWSTR(title.as_mut_ptr()),
        ..Default::default()
    };
    win::send(
        list,
        LVM_INSERTCOLUMNW,
        index,
        &column as *const LVCOLUMNW as isize,
    );
}

pub fn set_column_width(list: HWND, index: usize, width: i32) {
    win::send(list, LVM_SETCOLUMNWIDTH, index, width as isize);
}

pub fn clear(list: HWND) {
    win::send(list, LVM_DELETEALLITEMS, 0, 0);
}

pub fn count(list: HWND) -> usize {
    usize::try_from(win::send(list, LVM_GETITEMCOUNT, 0, 0)).unwrap_or(0)
}

/// Appends a row; `cells[0]` is the item text, the rest are sub-items.
pub fn add_row(list: HWND, cells: &[String]) {
    let row = count(list) as i32;
    for (column, cell) in cells.iter().enumerate() {
        let mut text = wide(cell);
        let item = LVITEMW {
            mask: LVIF_TEXT,
            iItem: row,
            iSubItem: column as i32,
            pszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        };
        let message = if column == 0 {
            LVM_INSERTITEMW
        } else {
            LVM_SETITEMTEXTW
        };
        win::send(
            list,
            message,
            row as usize,
            &item as *const LVITEMW as isize,
        );
    }
}

pub fn selected(list: HWND) -> Option<usize> {
    usize::try_from(win::send(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED)).ok()
}

pub fn select(list: HWND, index: usize) {
    let state = LVIS_SELECTED | LVIS_FOCUSED;
    let item = LVITEMW {
        mask: LIST_VIEW_ITEM_FLAGS(0),
        state: windows::Win32::UI::Controls::LIST_VIEW_ITEM_STATE_FLAGS(state),
        stateMask: windows::Win32::UI::Controls::LIST_VIEW_ITEM_STATE_FLAGS(state),
        ..Default::default()
    };
    win::send(
        list,
        LVM_SETITEMSTATE,
        index,
        &item as *const LVITEMW as isize,
    );
}

/// Starts in-place editing of a row's first column.
pub fn edit_label(list: HWND, index: usize) {
    win::focus(list);
    win::send(list, LVM_EDITLABELW, index, 0);
}

/// Dark or light colours for the list and its header.
pub fn apply_colors(list: HWND, dark: bool, background: COLORREF, text: COLORREF) {
    let header = HWND(win::send(list, LVM_GETHEADER, 0, 0) as *mut core::ffi::c_void);
    if dark {
        win::set_theme(list, Some("DarkMode_Explorer"));
        if !header.is_invalid() {
            win::set_theme(header, Some("DarkMode_ItemsView"));
        }
    } else {
        win::set_theme(list, Some("Explorer"));
        if !header.is_invalid() {
            win::reset_theme(header);
        }
    }
    win::send(list, LVM_SETBKCOLOR, 0, background.0 as isize);
    win::send(list, LVM_SETTEXTBKCOLOR, 0, background.0 as isize);
    win::send(list, LVM_SETTEXTCOLOR, 0, text.0 as isize);
}

/// The notification header behind a WM_NOTIFY lparam.
pub fn notify_header(lparam: isize) -> Option<NMHDR> {
    if lparam == 0 {
        return None;
    }
    // SAFETY: WM_NOTIFY's lparam points to an NMHDR (or a larger struct starting with one) that
    // stays valid for the duration of the message; we copy the header out.
    Some(unsafe { *(lparam as *const NMHDR) })
}

/// The edited text of an LVN_ENDLABELEDITW notification; None when the edit was cancelled.
pub fn end_label_text(lparam: isize) -> Option<(usize, String)> {
    if lparam == 0 {
        return None;
    }
    // SAFETY: for LVN_ENDLABELEDITW the lparam points to an NMLVDISPINFOW valid for the
    // duration of the message; pszText is null on cancel or a null-terminated string.
    unsafe {
        let info = &*(lparam as *const NMLVDISPINFOW);
        if info.item.pszText.is_null() {
            return None;
        }
        let text = info.item.pszText.to_string().unwrap_or_default();
        Some((usize::try_from(info.item.iItem).unwrap_or(0), text))
    }
}
