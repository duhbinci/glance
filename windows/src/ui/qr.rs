//! The pairing QR code: encoded with `qrcode` into a small 32-bit DIB (one pixel per module,
//! with a quiet zone), then stretched onto the window with nearest-neighbour scaling.

#![allow(unsafe_code)]

use qrcode::QrCode;
use qrcode::types::Color;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, DIB_RGB_COLORS, HDC, SRCCOPY,
    SetStretchBltMode, StretchDIBits,
};

use super::win::Rect;

/// Quiet zone around the code, in modules.
const QUIET: usize = 4;

/// A QR code as BGRA pixels, one per module, including the quiet zone.
pub struct QrImage {
    pub side: usize,
    pub pixels: Vec<u32>,
}

impl QrImage {
    /// Encodes `payload`. None if it does not fit in a QR code.
    pub fn encode(payload: &str) -> Option<Self> {
        let code = QrCode::new(payload.as_bytes()).ok()?;
        let width = code.width();
        let colors = code.to_colors();
        let side = width + QUIET * 2;
        let mut pixels = vec![0x00ff_ffffu32; side * side];
        for y in 0..width {
            for x in 0..width {
                if colors[y * width + x] == Color::Dark {
                    pixels[(y + QUIET) * side + x + QUIET] = 0x0000_0000;
                }
            }
        }
        Some(Self { side, pixels })
    }

    /// The largest square inside `area` that is a whole multiple of the module count, centred.
    pub fn fit(&self, area: Rect) -> Rect {
        let side = self.side as i32;
        let available = area.w.min(area.h);
        let scale = (available / side.max(1)).max(1);
        let size = scale * side;
        Rect::new(
            area.x + (area.w - size) / 2,
            area.y + (area.h - size) / 2,
            size,
            size,
        )
    }

    /// Paints the code into `target` on `hdc`.
    pub fn paint(&self, hdc: HDC, target: Rect) {
        let side = self.side as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the DC is the one BeginPaint returned; `pixels` holds side*side BGRA values
        // described by `info`, and both outlive the call.
        unsafe {
            SetStretchBltMode(hdc, COLORONCOLOR);
            StretchDIBits(
                hdc,
                target.x,
                target.y,
                target.w,
                target.h,
                0,
                0,
                side,
                side,
                Some(self.pixels.as_ptr() as *const core::ffi::c_void),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn encodes_with_quiet_zone_and_finder() {
        let image = QrImage::encode("glance://pair?code=TEST").unwrap();
        assert!(image.side >= 21 + QUIET * 2);
        assert_eq!(image.pixels.len(), image.side * image.side);
        // Quiet zone is white, the top-left finder pattern starts dark.
        assert_eq!(image.pixels[0], 0x00ff_ffff);
        assert_eq!(image.pixels[QUIET * image.side + QUIET], 0);
    }

    #[test]
    fn fit_is_a_centred_multiple() {
        let image = QrImage::encode("glance://x").unwrap();
        let side = image.side as i32;
        let rect = image.fit(Rect::new(10, 20, 400, 300));
        assert_eq!(rect.w, rect.h);
        assert_eq!(rect.w % side, 0);
        assert!(rect.w <= 300);
        assert_eq!(rect.y, 20 + (300 - rect.h) / 2);
    }
}
