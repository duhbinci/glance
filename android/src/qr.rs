//! QR image decoding for camera frames and the bridge to the pairing flow.
//!
//! Camera frames arrive as greyscale luminance planes from Kotlin. Decoding is
//! done in Rust with `rqrr`; a decoded `glance://pair` URI is passed to the
//! registered pairing listener on the UI thread.

use std::sync::{Mutex, OnceLock};

type UriListener = Box<dyn Fn(String) + Send + Sync + 'static>;

static URI_LISTENER: OnceLock<Mutex<Option<UriListener>>> = OnceLock::new();

fn listener_slot() -> &'static Mutex<Option<UriListener>> {
    URI_LISTENER.get_or_init(|| Mutex::new(None))
}

/// Registers or clears the callback that receives decoded pairing QR text.
pub fn set_uri_listener(listener: Option<UriListener>) {
    let mut slot = match listener_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *slot = listener;
}

/// Passes one decoded URI to the pairing listener. Returns false when none is set.
pub fn dispatch_uri(uri: String) -> bool {
    let slot = match listener_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(listener) = slot.as_ref() {
        listener(uri);
        true
    } else {
        false
    }
}

/// Decodes the first Glance pairing QR finding in a greyscale luminance frame.
///
/// Dimensions are bounded before calling the decoder so malformed camera frames
/// cannot allocate unbounded memory or overflow arithmetic.
pub fn decode_luma(width: usize, height: usize, luma: &[u8]) -> Option<String> {
    const MAX_SIDE: usize = 4096;
    const MAX_PIXELS: usize = 4_000_000;
    if width < 16 || height < 16 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let pixels = width.checked_mul(height)?;
    if pixels > MAX_PIXELS || pixels != luma.len() {
        return None;
    }
    let at = |x: usize, y: usize| luma[y * width + x];
    decode_with(width, height, at)
        // Half size averages out camera noise and the pixel grid of a screen.
        .or_else(|| {
            decode_with(width / 2, height / 2, |x, y| {
                let (x, y) = (x * 2, y * 2);
                let sum = u16::from(at(x, y))
                    + u16::from(at(x + 1, y))
                    + u16::from(at(x, y + 1))
                    + u16::from(at(x + 1, y + 1));
                (sum / 4) as u8
            })
        })
        // Light on dark, as a dark terminal theme may draw it.
        .or_else(|| decode_with(width, height, |x, y| 255 - at(x, y)))
}

fn decode_with(width: usize, height: usize, at: impl Fn(usize, usize) -> u8) -> Option<String> {
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(width, height, at);
    for grid in image.detect_grids() {
        if let Ok((_, text)) = grid.decode()
            && text.len() <= 1024
            && text.starts_with("glance://pair")
        {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn rejects_bad_dimensions_before_decoding() {
        assert_eq!(decode_luma(0, 0, &[]), None);
        assert_eq!(decode_luma(4, 4, &[0; 16]), None);
        assert_eq!(decode_luma(100, 100, &[0; 10]), None);
        assert_eq!(decode_luma(5000, 5000, &[]), None);
    }

    /// Renders `text` as a QR code into a greyscale frame with a quiet border.
    fn render_qr(text: &str) -> (usize, usize, Vec<u8>) {
        let code = qrcode::QrCode::new(text.as_bytes()).unwrap();
        let width = code.width();
        let colors = code.to_colors();
        let scale = 4usize;
        let quiet = 4usize;
        let side = (width + quiet * 2) * scale;
        let mut luma = vec![255u8; side * side];
        for y in 0..side {
            for x in 0..side {
                let module_x = x / scale;
                let module_y = y / scale;
                if module_x >= quiet
                    && module_y >= quiet
                    && module_x < quiet + width
                    && module_y < quiet + width
                {
                    let index = (module_y - quiet) * width + (module_x - quiet);
                    if colors[index] == qrcode::types::Color::Dark {
                        luma[y * side + x] = 0;
                    }
                }
            }
        }
        (side, side, luma)
    }

    #[test]
    fn decodes_a_generated_pairing_qr_code() {
        let uri = "glance://pair?v=1&id=h0123456789abcdef&n=Test%20helper&a=192.0.2.10:47800&fp=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&c=0123456789AB";
        let (width, height, luma) = render_qr(uri);
        let decoded = decode_luma(width, height, &luma).unwrap();
        assert_eq!(decoded, uri);
    }

    #[test]
    fn decodes_washed_out_inverted_and_noisy_codes() {
        let uri = "glance://pair?v=1&id=h0123456789abcdef&n=Legion&a=192.0.2.10:47800&a=192.0.2.11:47800&fp=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&c=0123456789AB";
        let (width, height, luma) = render_qr(uri);
        // The greys of a themed terminal, dark and light swapped.
        let inverted: Vec<u8> = luma
            .iter()
            .map(|value| if *value == 0 { 192 } else { 96 })
            .collect();
        assert_eq!(decode_luma(width, height, &inverted).as_deref(), Some(uri));
        let mut seed = 7u32;
        let noisy: Vec<u8> = luma
            .iter()
            .map(|value| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 24) as i32 - 128;
                (i32::from(*value) / 2 + 64 + noise / 4).clamp(0, 255) as u8
            })
            .collect();
        assert_eq!(decode_luma(width, height, &noisy).as_deref(), Some(uri));
    }

    #[test]
    fn ignores_qr_codes_that_are_not_pairing_offers() {
        for text in [
            "https://example.com/",
            "glance://oauth?code=1",
            "plain text",
        ] {
            let (width, height, luma) = render_qr(text);
            assert_eq!(decode_luma(width, height, &luma), None, "decoded {text}");
        }
    }

    #[test]
    fn dispatch_reaches_listener_or_reports_missing() {
        set_uri_listener(None);
        assert!(!dispatch_uri("glance://pair".to_owned()));
        let first = Arc::new(AtomicBool::new(false));
        let first_clone = Arc::clone(&first);
        set_uri_listener(Some(Box::new(move |_| {
            first_clone.store(true, Ordering::SeqCst);
        })));
        let seen = Arc::new(AtomicBool::new(false));
        let seen_clone = Arc::clone(&seen);
        set_uri_listener(Some(Box::new(move |uri| {
            if uri == "glance://pair" {
                seen_clone.store(true, Ordering::SeqCst);
            }
        })));
        assert!(dispatch_uri("glance://pair".to_owned()));
        assert!(seen.load(Ordering::SeqCst));
        assert!(
            !first.load(Ordering::SeqCst),
            "old listener was not replaced"
        );
        set_uri_listener(None);
        assert!(!dispatch_uri("glance://pair".to_owned()));
    }
}
