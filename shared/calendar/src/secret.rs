//! Secrets kept out of debug output, errors and SQLite.

use std::fmt;

use zeroize::Zeroize;

/// A short secret such as a private calendar link or an app-specific password.
#[derive(Clone, PartialEq, Eq, Zeroize)]
#[zeroize(drop)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a secret value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Reads the secret for a request or credential store call.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when the secret has no bytes.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretString(..)")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_secret() {
        let secret = SecretString::new("not-a-real-token");
        assert_eq!(format!("{secret:?}"), "SecretString(..)");
        assert!(!format!("{secret:?}").contains("not-a-real-token"));
        assert_eq!(secret.as_str(), "not-a-real-token");
        assert!(!secret.is_empty());
        assert!(SecretString::new("").is_empty());
    }
}
