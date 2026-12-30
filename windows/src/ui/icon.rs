//! The notification-area icon, from the program's own resources (`res/helper.ico`).

#![allow(unsafe_code)]

use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
};
use windows::core::PCWSTR;

use super::win;

/// The icon's id in `res/app.rc`.
const RESOURCE: usize = 1;

/// An icon handle, destroyed on drop.
pub struct Icon(pub HICON);

impl Icon {
    /// Loads the icon at `size` pixels, or a null icon if it is missing.
    pub fn new(size: u32) -> Self {
        let size = i32::try_from(size).unwrap_or(16);
        // SAFETY: a resource id in place of a name is the documented use (MAKEINTRESOURCE).
        let loaded = unsafe {
            LoadImageW(
                Some(win::instance()),
                PCWSTR(RESOURCE as *const u16),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
        };
        Self(loaded.map(|handle| HICON(handle.0)).unwrap_or_default())
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the icon was loaded without LR_SHARED and is owned by this value.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}
