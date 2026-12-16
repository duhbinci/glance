//! App version and licence notice text shown on the About screen.

/// Display name of the app.
pub const APP_NAME: &str = "Glance";
/// Shared workspace version of the app and helpers.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Licence of Glance itself.
pub const LICENCE_NAME: &str = "MIT";
/// Short licence line for the Settings/About page.
pub const LICENCE_SUMMARY: &str = "Glance is free software under the MIT Licence.";
/// Full MIT licence text.
pub const MIT_LICENSE_TEXT: &str = "\
MIT License

Copyright (c) 2026 Glance contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.";

/// Attribution shown alongside Slint's `AboutSlint` widget in About.
pub const SLINT_NOTICE: &str = "Glance uses Slint (https://slint.dev) under the Slint Royalty-free Desktop, Mobile, and Web Applications Licence.";

/// Notice for the bundled text fonts.
pub const FONT_NOTICE: &str =
    "Fonts: Noto Sans, Noto Sans Mono and Mukta (SIL Open Font Licence 1.1).";

/// Attribution for OS crates used by the Rust backend.
pub const THIRD_PARTY_NOTICE: &str =
    "Built with Rust. Third-party crate licences ship with the source build.";

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn version_and_notices_are_present() {
        assert_eq!(APP_NAME, "Glance");
        assert!(!APP_VERSION.is_empty());
        assert_eq!(LICENCE_NAME, "MIT");
        assert!(LICENCE_SUMMARY.contains("MIT"));
        assert!(MIT_LICENSE_TEXT.contains("Permission is hereby granted"));
        assert!(MIT_LICENSE_TEXT.contains("THE SOFTWARE IS PROVIDED"));
        assert!(SLINT_NOTICE.contains("Slint"));
        assert!(SLINT_NOTICE.contains("https://slint.dev"));
        assert!(SLINT_NOTICE.contains("Royalty-free"));
        assert!(FONT_NOTICE.contains("Noto Sans"));
    }
}
