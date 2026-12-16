//! ICS link fallback provider for company feeds that block Graph access.

use url::Url;

use crate::error::CalendarError;
use crate::http::{HttpRequest, HttpTransport};
use crate::ics::{MAX_ICS_BYTES, parse_ics};
use crate::model::{Event, TimeRange};

/// Read-only HTTP(S) ICS feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IcsLinkProvider {
    url: String,
}

impl IcsLinkProvider {
    /// Validates the feed URL without making a request.
    pub fn new(url: impl Into<String>) -> Result<Self, CalendarError> {
        let url = url.into().trim().to_owned();
        let parsed =
            Url::parse(&url).map_err(|_| CalendarError::MissingSetting("ICS link is not valid"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(CalendarError::MissingSetting(
                "ICS link must use http or https",
            ));
        }
        if url.len() > 2048 {
            return Err(CalendarError::MissingSetting("ICS link is too long"));
        }
        Ok(Self { url })
    }

    /// Feed URL stored in settings.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Downloads and parses the feed within a bounded time window.
    pub fn fetch_events(
        &self,
        transport: &dyn HttpTransport,
        account_id: &str,
        calendar_id: &str,
        range: TimeRange,
    ) -> Result<Vec<Event>, CalendarError> {
        let request = HttpRequest::get(&self.url)
            .header("Accept", "text/calendar, text/plain;q=0.9, */*;q=0.5")
            .header("User-Agent", "Glance/0.1");
        let response = transport.send(&request)?;
        match response.status {
            200..=299 => {}
            401 | 410 => return Err(CalendarError::AuthExpired),
            403 => {
                return Err(CalendarError::AccessDenied(
                    "ICS link refused access; check that the link is still shared".to_owned(),
                ));
            }
            404 => return Err(CalendarError::Api("ICS link was not found".to_owned())),
            429 => {
                return Err(CalendarError::Api(
                    "ICS server rate limit reached".to_owned(),
                ));
            }
            other => {
                return Err(CalendarError::Api(format!(
                    "ICS server returned HTTP {other}"
                )));
            }
        }
        if response.body.len() > MAX_ICS_BYTES {
            return Err(CalendarError::TooLarge);
        }
        let text = response.text().map_err(CalendarError::Http)?;
        parse_ics(&text, account_id, calendar_id, None, range)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use crate::http::HttpResponse;

    struct Mock(HttpResponse);

    impl HttpTransport for Mock {
        fn send(&self, _request: &HttpRequest) -> Result<HttpResponse, HttpError> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn downloads_and_parses_feed() {
        let body = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:fallback\nSUMMARY:Company holiday\nDTSTART;VALUE=DATE:20261225\nEND:VEVENT\nEND:VCALENDAR\n";
        let mock = Mock(HttpResponse {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "text/calendar".to_owned())],
            body: body.as_bytes().to_vec(),
        });
        let provider = IcsLinkProvider::new("https://example.test/team.ics").unwrap();
        let range = TimeRange::new(
            "2026-12-01T00:00:00Z".parse().unwrap(),
            "2027-01-01T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let events = provider
            .fetch_events(&mock, "work", "ics-feed", range)
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].uid, "fallback");
        assert_eq!(events[0].title, "Company holiday");
        assert!(events[0].all_day);
    }

    #[test]
    fn refuses_bad_urls_and_reports_auth_errors() {
        assert!(IcsLinkProvider::new("ftp://example.test/feed.ics").is_err());
        let provider = IcsLinkProvider::new("https://example.test/private.ics").unwrap();
        let range = TimeRange::new(
            "2026-12-01T00:00:00Z".parse().unwrap(),
            "2027-01-01T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let denied = Mock(HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: Vec::new(),
        });
        assert!(matches!(
            provider.fetch_events(&denied, "work", "ics", range),
            Err(CalendarError::AccessDenied(_))
        ));
    }
}
