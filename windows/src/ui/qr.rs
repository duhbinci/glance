//! The pairing QR code as a picture, with whole pixels per module.

use qrcode::QrCode;
use qrcode::types::Color;
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

/// Quiet zone around the code, in modules.
const QUIET: usize = 4;
/// The picture is at least this wide, so it stays sharp when it is scaled to the window.
const MIN_SIDE: usize = 700;

/// Black on white, or None if `payload` does not fit in a QR code.
fn buffer(payload: &str) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let code = QrCode::new(payload.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let modules = width + QUIET * 2;
    let scale = MIN_SIDE.div_ceil(modules);
    let side = modules * scale;
    let mut buffer = SharedPixelBuffer::new(u32::try_from(side).ok()?, u32::try_from(side).ok()?);
    for (index, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (index % side / scale, index / side / scale);
        let dark = (QUIET..QUIET + width).contains(&x)
            && (QUIET..QUIET + width).contains(&y)
            && colors[(y - QUIET) * width + x - QUIET] == Color::Dark;
        *pixel = if dark {
            Rgb8Pixel::new(0, 0, 0)
        } else {
            Rgb8Pixel::new(255, 255, 255)
        };
    }
    Some(buffer)
}

/// The picture of the code for `payload`.
pub fn image(payload: &str) -> Option<Image> {
    buffer(payload).map(Image::from_rgb8)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn has_a_quiet_zone_and_a_finder() {
        let image = buffer("glance://pair?code=TEST").unwrap();
        let side = image.width() as usize;
        assert!(side >= MIN_SIDE);
        assert_eq!(image.height() as usize, side);
        let modules = QrCode::new(b"glance://pair?code=TEST").unwrap().width() + QUIET * 2;
        assert_eq!(side % modules, 0, "every module has the same whole size");
        let scale = side / modules;
        let at = |x: usize, y: usize| image.as_slice()[y * side + x].r;
        assert_eq!(at(QUIET * scale - 1, QUIET * scale), 255);
        assert_eq!(at(QUIET * scale, QUIET * scale), 0);
    }
}
