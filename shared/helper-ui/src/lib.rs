//! The window of the computer helpers (`ui/helper.slint`), shared by Windows, Linux and the Mac,
//! and the wording they have in common.

pub mod qr;

#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod generated {
    slint::include_modules!();
}
pub use generated::{HelperWindow, PhoneRow, ResultRow, SecretRow};

/// "Expires in 4:59", or "Expired".
pub fn countdown_text(remaining_ms: u64) -> String {
    if remaining_ms == 0 {
        return "Expired".to_string();
    }
    let seconds = remaining_ms.div_ceil(1000);
    format!("Expires in {}:{:02}", seconds / 60, seconds % 60)
}

/// The text with its first letter in upper case.
pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_down_in_minutes_and_seconds() {
        assert_eq!(countdown_text(0), "Expired");
        assert_eq!(countdown_text(1), "Expires in 0:01");
        assert_eq!(countdown_text(299_001), "Expires in 5:00");
        assert_eq!(countdown_text(65_000), "Expires in 1:05");
        assert_eq!(capitalize("view only"), "View only");
        assert_eq!(capitalize(""), "");
    }
}
