//! Errors shared by calendar providers and account storage.

use thiserror::Error;

/// Errors returned by calendar parsing, sign-in, sync and storage.
#[derive(Debug, Error)]
pub enum CalendarError {
    /// A network request could not be completed.
    #[error("{0}")]
    Http(#[from] HttpError),
    /// The response could not be understood.
    #[error("invalid calendar data: {0}")]
    Parse(String),
    /// The server refused the request shape.
    #[error("calendar provider rejected the request: {0}")]
    Api(String),
    /// Sign-in expired; the account needs the user to sign in again.
    #[error("sign-in expired; sign in again")]
    AuthExpired,
    /// The provider refused access, for example because a company blocked calendar access.
    #[error("access denied: {0}")]
    AccessDenied(String),
    /// The user cancelled or the provider rejected the sign-in.
    #[error("sign-in failed: {0}")]
    SignInFailed(String),
    /// A required setting is missing.
    #[error("{0}")]
    MissingSetting(&'static str),
    /// Input exceeded a safety limit.
    #[error("input is too large")]
    TooLarge,
    /// Stored credentials or settings could not be read.
    #[error("calendar storage error: {0}")]
    Storage(String),
}

/// Transport-level errors. Messages never include request headers or bodies.
#[derive(Debug, Error)]
pub enum HttpError {
    /// The URL is malformed or uses a scheme other than http/https.
    #[error("invalid URL: {0}")]
    InvalidUrl(&'static str),
    /// DNS or TCP connection failed.
    #[error("connection failed: {0}")]
    Connect(String),
    /// The TLS handshake or stream failed.
    #[error("secure connection failed: {0}")]
    Tls(String),
    /// The HTTP response was malformed.
    #[error("invalid HTTP response: {0}")]
    Protocol(&'static str),
    /// The response body exceeded the allowed size.
    #[error("response is too large")]
    TooLarge,
    /// A request timed out.
    #[error("request timed out")]
    Timeout,
    /// The caller provided an invalid header or method.
    #[error("invalid HTTP request: {0}")]
    InvalidRequest(&'static str),
    /// Too many redirects.
    #[error("too many redirects")]
    TooManyRedirects,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn errors_render_readable_messages() {
        let http = HttpError::InvalidUrl("bad");
        assert_eq!(http.to_string(), "invalid URL: bad");
        assert_eq!(CalendarError::from(http).to_string(), "invalid URL: bad");
        assert_eq!(
            CalendarError::Parse("x".to_owned()).to_string(),
            "invalid calendar data: x"
        );
        assert_eq!(
            CalendarError::Api("x".to_owned()).to_string(),
            "calendar provider rejected the request: x"
        );
        assert_eq!(
            CalendarError::AuthExpired.to_string(),
            "sign-in expired; sign in again"
        );
        assert_eq!(
            CalendarError::AccessDenied("x".to_owned()).to_string(),
            "access denied: x"
        );
        assert_eq!(
            CalendarError::SignInFailed("x".to_owned()).to_string(),
            "sign-in failed: x"
        );
        assert_eq!(
            CalendarError::MissingSetting("x is missing").to_string(),
            "x is missing"
        );
        assert_eq!(CalendarError::TooLarge.to_string(), "input is too large");
        assert_eq!(
            CalendarError::Storage("x".to_owned()).to_string(),
            "calendar storage error: x"
        );
        assert_eq!(
            HttpError::Connect("x".to_owned()).to_string(),
            "connection failed: x"
        );
        assert_eq!(
            HttpError::Tls("x".to_owned()).to_string(),
            "secure connection failed: x"
        );
        assert_eq!(
            HttpError::Protocol("x").to_string(),
            "invalid HTTP response: x"
        );
        assert_eq!(HttpError::TooLarge.to_string(), "response is too large");
        assert_eq!(HttpError::Timeout.to_string(), "request timed out");
        assert_eq!(
            HttpError::InvalidRequest("x").to_string(),
            "invalid HTTP request: x"
        );
        assert_eq!(
            HttpError::TooManyRedirects.to_string(),
            "too many redirects"
        );
    }
}
