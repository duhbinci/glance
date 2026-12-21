//! The tray and window icon, drawn in code: a periwinkle rounded square with a small white
//! display (screen and stand).

#![allow(unsafe_code)]

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

/// Glance periwinkle.
const ACCENT: (f32, f32, f32) = (123.0, 131.0, 235.0);

/// Signed distance from (x, y) to a rounded rectangle (negative inside).
fn rounded_rect_distance(
    x: f32,
    y: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> f32 {
    let cx = (left + right) / 2.0;
    let cy = (top + bottom) / 2.0;
    let hx = (right - left) / 2.0 - radius;
    let hy = (bottom - top) / 2.0 - radius;
    let dx = (x - cx).abs() - hx;
    let dy = (y - cy).abs() - hy;
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

/// Coverage (0..1) of a pixel centred `distance` from an edge.
fn coverage(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// Premultiplied BGRA pixels, top row first, `size`×`size`.
pub fn pixels(size: u32) -> Vec<u32> {
    let s = size as f32;
    let unit = s / 32.0;
    let mut out = Vec::with_capacity((size * size) as usize);
    for row in 0..size {
        for col in 0..size {
            let x = col as f32 + 0.5;
            let y = row as f32 + 0.5;
            let tile = coverage(rounded_rect_distance(
                x,
                y,
                1.0 * unit,
                1.0 * unit,
                s - unit,
                s - unit,
                7.0 * unit,
            ));
            // White display: screen outline, then the stand and its foot.
            let screen_outer = rounded_rect_distance(
                x,
                y,
                7.0 * unit,
                8.0 * unit,
                25.0 * unit,
                21.0 * unit,
                2.0 * unit,
            );
            let screen_inner = rounded_rect_distance(
                x,
                y,
                9.5 * unit,
                10.5 * unit,
                22.5 * unit,
                18.5 * unit,
                0.5 * unit,
            );
            let frame = coverage(screen_outer).min(1.0 - coverage(screen_inner));
            let neck = coverage(rounded_rect_distance(
                x,
                y,
                14.5 * unit,
                21.0 * unit,
                17.5 * unit,
                24.5 * unit,
                0.0,
            ));
            let foot = coverage(rounded_rect_distance(
                x,
                y,
                11.0 * unit,
                24.0 * unit,
                21.0 * unit,
                26.0 * unit,
                1.0 * unit,
            ));
            let white = frame.max(neck).max(foot) * tile;
            let alpha = tile;
            let mix = |accent: f32| accent * (1.0 - white) + 255.0 * white;
            let premultiply = |channel: f32| (channel * alpha).round().clamp(0.0, 255.0) as u32;
            let (r, g, b) = (mix(ACCENT.0), mix(ACCENT.1), mix(ACCENT.2));
            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
            out.push(a << 24 | premultiply(r) << 16 | premultiply(g) << 8 | premultiply(b));
        }
    }
    out
}

/// An icon handle, destroyed on drop.
pub struct Icon(pub HICON);

impl Icon {
    /// Draws the icon at `size` pixels. Returns a null icon if GDI fails.
    pub fn new(size: u32) -> Self {
        Self(create_icon(size, &pixels(size)).unwrap_or_default())
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the icon was created by CreateIconIndirect and is owned by this value.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

/// Builds an alpha icon from premultiplied BGRA pixels.
fn create_icon(size: u32, pixels: &[u32]) -> Option<HICON> {
    let side = size as i32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            biHeight: -side, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the DIB section is created with the size of `pixels`; we copy exactly
    // size*size u32 values into it. The mask and colour bitmaps are deleted after
    // CreateIconIndirect, which copies them.
    unsafe {
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() || pixels.len() < (size * size) as usize {
            let _ = DeleteObject(HGDIOBJ(color.0));
            return None;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, (size * size) as usize);
        let mask_bits = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
        let mask = CreateBitmap(
            side,
            side,
            1,
            1,
            Some(mask_bits.as_ptr() as *const core::ffi::c_void),
        );
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_clear_and_tile_is_opaque() {
        let size = 32;
        let image = pixels(size);
        assert_eq!(image.len(), 32 * 32);
        assert_eq!(image[0] >> 24, 0, "top-left corner is transparent");
        // Just inside the left edge, half way down: periwinkle, opaque.
        let edge = image[(16 * size + 3) as usize];
        assert_eq!(edge >> 24, 255);
        assert_eq!(edge & 0xff, 235);
        // On the screen frame: white.
        let frame = image[(15 * size + 8) as usize];
        assert_eq!(frame & 0x00ff_ffff, 0x00ff_ffff);
    }
}
