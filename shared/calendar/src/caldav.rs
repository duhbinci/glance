//! CalDAV discovery, calendar listing and REPORT sync for iCloud and other servers.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use roxmltree::{Document, Node};
use url::Url;

use crate::error::CalendarError;
use crate::http::{HttpRequest, HttpResponse, HttpTransport};
use crate::ics::{MAX_ICS_BYTES, parse_ics};
use crate::model::{CalendarInfo, Event, TimeRange};
use crate::secret::SecretString;

/// iCloud's CalDAV entry point. Users still need an app-specific password.
pub const ICLOUD_CALDAV_URL: &str = "https://caldav.icloud.com/";
const MAX_CALENDARS: usize = 256;
const MAX_CALENDAR_RESPONSES: usize = 20_000;
const MAX_XML_BYTES: usize = 4 * 1024 * 1024;

/// Username and app-specific password for one CalDAV account.
#[derive(Clone)]
pub struct CalDavCredentials {
    /// Login name, usually an Apple ID or email address.
    pub username: String,
    /// App-specific password, kept out of debug output.
    pub password: SecretString,
}

impl fmt::Debug for CalDavCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CalDavCredentials")
            .field("username", &self.username)
            .field("password", &self.password)
            .finish()
    }
}

/// One calendar returned by CalDAV discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalDavCalendar {
    /// Normalised calendar metadata; `id` is the absolute calendar URL.
    pub info: CalendarInfo,
    /// Calendar collection URL used for REPORT.
    pub url: String,
}

/// Stateless CalDAV provider configured for one account.
#[derive(Clone)]
pub struct CalDavProvider {
    server_url: String,
    username: String,
    password: SecretString,
}

impl fmt::Debug for CalDavProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CalDavProvider")
            .field("server_url", &self.server_url)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl CalDavProvider {
    /// Validates the server URL and credentials without making a request.
    pub fn new(
        server_url: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Result<Self, CalendarError> {
        let server_url = server_url.into().trim().to_owned();
        let username_raw = username.into();
        if username_raw.chars().any(char::is_control) {
            return Err(CalendarError::MissingSetting(
                "CalDAV username is missing or invalid",
            ));
        }
        let username = username_raw.trim().to_owned();
        let password = password.into();
        let url = Url::parse(&server_url)
            .map_err(|_| CalendarError::MissingSetting("CalDAV server URL is not valid"))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(CalendarError::MissingSetting(
                "CalDAV server URL must use http or https",
            ));
        }
        if username.is_empty() || username.len() > 254 || username.chars().any(char::is_control) {
            return Err(CalendarError::MissingSetting(
                "CalDAV username is missing or invalid",
            ));
        }
        if password.is_empty() || password.len() > 1024 || password.chars().any(char::is_control) {
            return Err(CalendarError::MissingSetting(
                "CalDAV app-specific password is missing or invalid",
            ));
        }
        Ok(Self {
            server_url,
            username,
            password: SecretString::new(password),
        })
    }

    /// Server URL shown in settings.
    pub fn server_url(&self) -> &str {
        &self.server_url
    }

    fn authorization(&self) -> String {
        let credentials = format!("{}:{}", self.username, self.password.as_str());
        format!("Basic {}", STANDARD.encode(credentials))
    }

    /// Discovers calendars under the user's calendar home.
    pub fn list_calendars(
        &self,
        transport: &dyn HttpTransport,
    ) -> Result<Vec<CalDavCalendar>, CalendarError> {
        let base = Url::parse(&self.server_url)
            .map_err(|_| CalendarError::MissingSetting("CalDAV server URL is not valid"))?;
        let authorization = self.authorization();
        let principal_body = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<d:propfind xmlns:d=\"DAV:\"><d:prop><d:current-user-principal/></d:prop></d:propfind>";
        let response = dav_request(
            transport,
            "PROPFIND",
            &self.server_url,
            &authorization,
            Some("0"),
            principal_body,
        )?;
        let principal = parse_href_response(&response, "current-user-principal")?
            .and_then(|href| resolve(&base, &href).ok())
            .unwrap_or_else(|| self.server_url.clone());
        let principal_url = Url::parse(&principal)
            .map_err(|_| CalendarError::Parse("CalDAV principal URL is invalid".to_owned()))?;

        let home_body = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<d:propfind xmlns:d=\"DAV:\"><d:prop><d:calendar-home-set/></d:prop></d:propfind>";
        let home_response = dav_request(
            transport,
            "PROPFIND",
            &principal,
            &authorization,
            Some("0"),
            home_body,
        )?;
        let home_href = parse_href_response(&home_response, "calendar-home-set")?;
        let home = match home_href {
            Some(href) => resolve(&principal_url, &href)?,
            None => principal.clone(),
        };
        let home_url = Url::parse(&home)
            .map_err(|_| CalendarError::Parse("CalDAV calendar home URL is invalid".to_owned()))?;

        let list_body = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<d:propfind xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\" xmlns:a=\"http://apple.com/ns/ical/\">\
<d:prop><d:displayname/><d:resourcetype/><d:supported-calendar-component-set/><a:calendar-color/></d:prop>\
</d:propfind>";
        let list_response = dav_request(
            transport,
            "PROPFIND",
            &home,
            &authorization,
            Some("1"),
            list_body,
        )?;
        parse_calendar_list(&list_response, &home_url)
    }

    /// Fetches and expands events from every discovered calendar.
    pub fn fetch_events(
        &self,
        transport: &dyn HttpTransport,
        account_id: &str,
        range: TimeRange,
    ) -> Result<Vec<Event>, CalendarError> {
        let calendars = self.list_calendars(transport)?;
        let mut events = Vec::new();
        for calendar in calendars {
            let mut calendar_events =
                self.fetch_calendar_events(transport, account_id, &calendar, range)?;
            events.append(&mut calendar_events);
            if events.len() > 50_000 {
                return Err(CalendarError::TooLarge);
            }
        }
        events.sort_by(|left, right| {
            left.start
                .cmp(&right.start)
                .then_with(|| left.uid.cmp(&right.uid))
        });
        events.dedup_by(|left, right| left.uid == right.uid && left.start == right.start);
        Ok(events)
    }

    /// Fetches one calendar collection with a calendar-query REPORT.
    pub fn fetch_calendar_events(
        &self,
        transport: &dyn HttpTransport,
        account_id: &str,
        calendar: &CalDavCalendar,
        range: TimeRange,
    ) -> Result<Vec<Event>, CalendarError> {
        let authorization = self.authorization();
        let start = format_range_time(range.start);
        let end = format_range_time(range.end);
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
<d:prop><d:getetag/><c:calendar-data/></d:prop>\
<c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\">\
<c:time-range start=\"{start}\" end=\"{end}\"/>\
</c:comp-filter></c:comp-filter></c:filter>\
</c:calendar-query>"
        );
        let response = dav_request(
            transport,
            "REPORT",
            &calendar.url,
            &authorization,
            Some("1"),
            &body,
        )?;
        let text = response_text(&response)?;
        let document = Document::parse(&text)
            .map_err(|_| CalendarError::Parse("CalDAV REPORT XML is invalid".to_owned()))?;
        let owner = self
            .username
            .contains('@')
            .then_some(self.username.as_str());
        let mut events = Vec::new();
        let mut responses = 0usize;
        for node in document.descendants() {
            if !is_element(&node, "response") {
                continue;
            }
            responses += 1;
            if responses > MAX_CALENDAR_RESPONSES {
                return Err(CalendarError::TooLarge);
            }
            for data in node.descendants() {
                if !is_element(&data, "calendar-data") {
                    continue;
                }
                let ics = collect_text(&data);
                if ics.len() > MAX_ICS_BYTES {
                    return Err(CalendarError::TooLarge);
                }
                if ics.trim().is_empty() {
                    continue;
                }
                let mut parsed = parse_ics(&ics, account_id, &calendar.info.id, owner, range)?;
                events.append(&mut parsed);
            }
        }
        events.sort_by(|left, right| {
            left.start
                .cmp(&right.start)
                .then_with(|| left.uid.cmp(&right.uid))
        });
        events.dedup_by(|left, right| left.uid == right.uid && left.start == right.start);
        Ok(events)
    }

    /// Returns credentials for callers that build custom requests.
    pub fn credentials(&self) -> CalDavCredentials {
        CalDavCredentials {
            username: self.username.clone(),
            password: self.password.clone(),
        }
    }
}

fn dav_request(
    transport: &dyn HttpTransport,
    method: &str,
    url: &str,
    authorization: &str,
    depth: Option<&str>,
    body: &str,
) -> Result<HttpResponse, CalendarError> {
    let mut request = HttpRequest::new(method, url)
        .header("Authorization", authorization)
        .header("Accept", "application/xml, text/xml, */*")
        .header("User-Agent", "Glance/0.1")
        .body(body.as_bytes().to_vec());
    if !body.is_empty() {
        request = request.header("Content-Type", "application/xml; charset=utf-8");
    }
    if let Some(depth) = depth {
        request = request.header("Depth", depth);
    }
    let response = transport.send(&request)?;
    check_status(&response)?;
    Ok(response)
}

fn check_status(response: &HttpResponse) -> Result<(), CalendarError> {
    match response.status {
        200..=299 => Ok(()),
        401 => Err(CalendarError::AuthExpired),
        403 => Err(CalendarError::AccessDenied(
            "CalDAV server refused access; check the app-specific password".to_owned(),
        )),
        404 => Err(CalendarError::Api(
            "CalDAV resource was not found".to_owned(),
        )),
        429 => Err(CalendarError::Api(
            "CalDAV server rate limit reached".to_owned(),
        )),
        other => Err(CalendarError::Api(format!(
            "CalDAV server returned HTTP {other}"
        ))),
    }
}

fn response_text(response: &HttpResponse) -> Result<String, CalendarError> {
    let text = response.text().map_err(CalendarError::Http)?;
    if text.len() > MAX_XML_BYTES {
        return Err(CalendarError::TooLarge);
    }
    Ok(text)
}

fn parse_document(response: &HttpResponse) -> Result<String, CalendarError> {
    response_text(response)
}

fn parse_href_response(
    response: &HttpResponse,
    property: &str,
) -> Result<Option<String>, CalendarError> {
    let text = parse_document(response)?;
    let document = Document::parse(&text)
        .map_err(|_| CalendarError::Parse("CalDAV XML is invalid".to_owned()))?;
    for node in document.descendants() {
        if is_element(&node, property) {
            for child in node.children() {
                if is_element(&child, "href") {
                    let href = collect_text(&child);
                    if !href.trim().is_empty() && href.len() <= 2048 {
                        return Ok(Some(href.trim().to_owned()));
                    }
                }
            }
        }
    }
    Ok(None)
}

fn parse_calendar_list(
    response: &HttpResponse,
    base: &Url,
) -> Result<Vec<CalDavCalendar>, CalendarError> {
    let text = parse_document(response)?;
    let document = Document::parse(&text)
        .map_err(|_| CalendarError::Parse("CalDAV XML is invalid".to_owned()))?;
    let mut calendars = Vec::new();
    let mut seen = Vec::new();
    for node in document.descendants() {
        if !is_element(&node, "response") {
            continue;
        }
        let href = match node.children().find(|child| is_element(child, "href")) {
            Some(href) => collect_text(&href),
            None => continue,
        };
        if href.trim().is_empty() {
            continue;
        }
        let mut is_calendar = false;
        let mut supports_events = true;
        let mut has_component_set = false;
        let mut display_name = None;
        let mut color = None;
        for propstat in node
            .descendants()
            .filter(|child| is_element(child, "propstat"))
        {
            let ok = propstat
                .descendants()
                .find(|child| is_element(child, "status"))
                .map(|node| collect_text(&node))
                .map(|status| status.contains(" 200 ") || status.trim().ends_with("200 OK"))
                .unwrap_or(true);
            if !ok {
                continue;
            }
            for prop in propstat
                .descendants()
                .filter(|child| is_element(child, "prop"))
            {
                for item in prop.children() {
                    if is_element(&item, "resourcetype")
                        && item.children().any(|child| is_element(&child, "calendar"))
                    {
                        is_calendar = true;
                    }
                    if is_element(&item, "displayname") {
                        let value = collect_text(&item);
                        let trimmed = value.trim();
                        if !trimmed.is_empty() {
                            display_name = Some(trimmed.chars().take(256).collect::<String>());
                        }
                    }
                    if is_element(&item, "calendar-color") {
                        let value = collect_text(&item);
                        let trimmed = value.trim();
                        if trimmed.len() >= 7
                            && trimmed.starts_with('#')
                            && trimmed[1..7].bytes().all(|byte| byte.is_ascii_hexdigit())
                        {
                            color = Some(trimmed[..7].to_owned());
                        }
                    }
                    if is_element(&item, "supported-calendar-component-set") {
                        has_component_set = true;
                        supports_events = false;
                        for component in item.children().filter(|child| is_element(child, "comp")) {
                            if component
                                .attribute("name")
                                .is_some_and(|name| name.eq_ignore_ascii_case("VEVENT"))
                            {
                                supports_events = true;
                            }
                        }
                    }
                }
            }
        }
        if !is_calendar || (has_component_set && !supports_events) {
            continue;
        }
        let url = match resolve(base, href.trim()) {
            Ok(url) => url,
            Err(_) => continue,
        };
        if url.len() > 2048 || seen.contains(&url) {
            continue;
        }
        seen.push(url.clone());
        if calendars.len() >= MAX_CALENDARS {
            return Err(CalendarError::TooLarge);
        }
        let name = display_name.unwrap_or_else(|| {
            let path = Url::parse(&url)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .path_segments()
                        .and_then(|mut parts| parts.next_back().map(str::to_owned))
                })
                .unwrap_or_default();
            let decoded = percent_encoding::percent_decode_str(&path)
                .decode_utf8_lossy()
                .into_owned();
            if decoded.is_empty() {
                "Calendar".to_owned()
            } else {
                decoded
            }
        });
        calendars.push(CalDavCalendar {
            info: CalendarInfo {
                id: url.clone(),
                name,
                color,
            },
            url,
        });
    }
    Ok(calendars)
}

fn is_element(node: &Node<'_, '_>, name: &str) -> bool {
    node.is_element() && node.tag_name().name().eq_ignore_ascii_case(name)
}

fn collect_text(node: &Node<'_, '_>) -> String {
    let mut text = String::new();
    for descendant in node.descendants().filter(|child| child.is_text()) {
        if let Some(value) = descendant.text() {
            text.push_str(value);
        }
    }
    text
}

fn resolve(base: &Url, href: &str) -> Result<String, CalendarError> {
    let joined = base
        .join(href)
        .map_err(|_| CalendarError::Parse("CalDAV href is invalid".to_owned()))?;
    if !matches!(joined.scheme(), "http" | "https") || joined.host_str().is_none() {
        return Err(CalendarError::Parse(
            "CalDAV href points to another scheme".to_owned(),
        ));
    }
    Ok(joined.to_string())
}

fn format_range_time(timestamp: Timestamp) -> String {
    let local = timestamp.to_zoned_datetime(TimeZone::UTC);
    let date = local.date();
    let time = local.time();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        date.year(),
        date.month(),
        date.day(),
        time.hour(),
        time.minute(),
        time.second()
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use std::cell::RefCell;

    struct Mock {
        responses: RefCell<Vec<HttpResponse>>,
        requests: RefCell<Vec<HttpRequest>>,
    }

    impl Mock {
        fn new(responses: Vec<HttpResponse>) -> Self {
            Self {
                responses: RefCell::new(responses),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for Mock {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
            self.requests.borrow_mut().push(request.clone());
            let mut responses = self.responses.borrow_mut();
            if responses.is_empty() {
                return Err(HttpError::Protocol("no mock response"));
            }
            Ok(responses.remove(0))
        }
    }

    fn xml(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: vec![("Content-Type".to_owned(), "application/xml".to_owned())],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn discovers_calendars_and_fetches_events() {
        let mock = Mock::new(vec![
            xml(
                207,
                "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/principal/</d:href>\
<d:propstat><d:prop><d:current-user-principal><d:href>/123/principal/</d:href></d:current-user-principal></d:prop>\
<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>",
            ),
            xml(
                207,
                "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:propstat><d:prop>\
<d:calendar-home-set><d:href>/123/calendars/</d:href></d:calendar-home-set></d:prop>\
<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>",
            ),
            xml(
                207,
                "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\" xmlns:a=\"http://apple.com/ns/ical/\">\
<d:response><d:href>/123/calendars/home/</d:href><d:propstat><d:prop>\
<d:displayname>Home</d:displayname><d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
<c:supported-calendar-component-set><c:comp name=\"VEVENT\"/></c:supported-calendar-component-set>\
<a:calendar-color>#FF2968FF</a:calendar-color></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
<d:response><d:href>/123/calendars/reminders/</d:href><d:propstat><d:prop>\
<d:displayname>Reminders</d:displayname><d:resourcetype><c:calendar/></d:resourcetype>\
<c:supported-calendar-component-set><c:comp name=\"VTODO\"/></c:supported-calendar-component-set></d:prop>\
<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>",
            ),
            xml(
                207,
                "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
<d:response><d:href>/123/calendars/home/event.ics</d:href><d:propstat><d:prop>\
<c:calendar-data>BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:e1\nSUMMARY:Standup\nDTSTART:20261216T090000Z\nDURATION:PT15M\nEND:VEVENT\nEND:VCALENDAR</c:calendar-data>\
</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>",
            ),
        ]);
        let provider =
            CalDavProvider::new(ICLOUD_CALDAV_URL, "user@example.test", "app-specific").unwrap();
        let calendars = provider.list_calendars(&mock).unwrap();
        assert_eq!(calendars.len(), 1);
        assert_eq!(calendars[0].info.name, "Home");
        assert_eq!(calendars[0].info.color.as_deref(), Some("#FF2968"));
        assert_eq!(
            calendars[0].url,
            "https://caldav.icloud.com/123/calendars/home/"
        );

        let range = TimeRange::new(
            "2026-12-16T00:00:00Z".parse().unwrap(),
            "2026-12-17T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let events = provider
            .fetch_calendar_events(&mock, "icloud", &calendars[0], range)
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].uid, "e1");
        assert_eq!(
            events[0].calendar_id,
            "https://caldav.icloud.com/123/calendars/home/"
        );

        let requests = mock.requests.borrow();
        assert_eq!(requests[0].method, "PROPFIND");
        assert_eq!(requests[0].header_value("Depth"), Some("0"));
        assert_eq!(requests[1].url, "https://caldav.icloud.com/123/principal/");
        assert_eq!(requests[2].header_value("Depth"), Some("1"));
        assert_eq!(requests[3].method, "REPORT");
        let body = String::from_utf8_lossy(&requests[3].body);
        assert!(body.contains("time-range start=\"20261216T000000Z\" end=\"20261217T000000Z\""));
        assert!(
            requests[3]
                .header_value("Authorization")
                .unwrap()
                .starts_with("Basic ")
        );
        assert!(!format!("{provider:?}").contains("app-specific"));
    }

    #[test]
    fn reports_auth_expiry_and_access_denied() {
        let provider = CalDavProvider::new(ICLOUD_CALDAV_URL, "user@example.test", "pw").unwrap();
        let expired = Mock::new(vec![xml(401, "")]);
        assert!(matches!(
            provider.list_calendars(&expired),
            Err(CalendarError::AuthExpired)
        ));
        let denied = Mock::new(vec![xml(403, "")]);
        assert!(matches!(
            provider.list_calendars(&denied),
            Err(CalendarError::AccessDenied(_))
        ));
        assert!(CalDavProvider::new("ftp://example.test", "u", "p").is_err());
        assert!(CalDavProvider::new(ICLOUD_CALDAV_URL, "u\n", "p").is_err());
    }

    fn range() -> TimeRange {
        TimeRange::new(
            "2026-12-16T00:00:00Z".parse().unwrap(),
            "2026-12-17T00:00:00Z".parse().unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn validates_credentials_and_server_url() {
        assert!(CalDavProvider::new("not a url", "u", "p").is_err());
        assert!(CalDavProvider::new("ftp://example.test", "u", "p").is_err());
        assert!(CalDavProvider::new("https://example.test", "u\nx", "p").is_err());
        assert!(CalDavProvider::new("https://example.test", "", "p").is_err());
        assert!(CalDavProvider::new("https://example.test", "u".repeat(255), "p").is_err());
        assert!(CalDavProvider::new("https://example.test", "u", "").is_err());
        assert!(CalDavProvider::new("https://example.test", "u", "p\nq").is_err());
        assert!(CalDavProvider::new("https://example.test", "u", "p".repeat(1025)).is_err());
        let provider = CalDavProvider::new("  https://example.test  ", "  user  ", "pw").unwrap();
        assert_eq!(provider.server_url(), "https://example.test");
    }

    #[test]
    fn falls_back_to_server_url_for_missing_discovery_hrefs() {
        let empty = "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/x/</d:href></d:response></d:multistatus>";
        let calendar_list = "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/home/</d:href>\
<d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar xmlns:c=\"urn:ietf:params:xml:ns:caldav\"/></d:resourcetype></d:prop>\
<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>";
        let mock = Mock::new(vec![
            xml(207, empty),
            xml(207, empty),
            xml(207, calendar_list),
        ]);
        let provider = CalDavProvider::new("https://caldav.example.test/", "user", "pw").unwrap();
        let calendars = provider.list_calendars(&mock).unwrap();
        assert_eq!(calendars.len(), 1);
        assert_eq!(calendars[0].url, "https://caldav.example.test/home/");
        let requests = mock.requests.borrow();
        assert_eq!(requests[0].url, "https://caldav.example.test/");
        assert_eq!(requests[1].url, "https://caldav.example.test/");
        assert_eq!(requests[2].url, "https://caldav.example.test/");
    }

    #[test]
    fn rejects_a_calendar_home_on_another_scheme() {
        let principal = "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:propstat><d:prop>\
<d:current-user-principal><d:href>https://caldav.example.test/principal/</d:href></d:current-user-principal>\
</d:prop></d:propstat></d:response></d:multistatus>";
        let home = "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:propstat><d:prop>\
<d:calendar-home-set><d:href>ftp://example.test/</d:href></d:calendar-home-set>\
</d:prop></d:propstat></d:response></d:multistatus>";
        let mock = Mock::new(vec![xml(207, principal), xml(207, home)]);
        let provider = CalDavProvider::new("https://caldav.example.test/", "user", "pw").unwrap();
        assert!(matches!(
            provider.list_calendars(&mock),
            Err(CalendarError::Parse(_))
        ));
    }

    #[test]
    fn calendar_list_parsing_edge_cases() {
        let base = Url::parse("https://caldav.example.test/").unwrap();
        let body = r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response><d:href>/cal/team%20cal</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/team%20cal</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype><d:displayname>Duplicate</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/short/</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype><d:displayname>Short</d:displayname><a:calendar-color xmlns:a="http://apple.com/ns/ical/">#123</a:calendar-color></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/badcolor/</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype><d:displayname>Bad</d:displayname><a:calendar-color xmlns:a="http://apple.com/ns/ical/">#GGGGGGGG</a:calendar-color></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/not200/</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype><d:displayname>Gone</d:displayname></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/tasks/</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype><c:supported-calendar-component-set><c:comp name="VTODO"/></c:supported-calendar-component-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype></d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let calendars = parse_calendar_list(&xml(207, body), &base).unwrap();
        let names: Vec<&str> = calendars
            .iter()
            .map(|calendar| calendar.info.name.as_str())
            .collect();
        assert_eq!(names, vec!["team cal", "Calendar", "Short", "Bad"]);
        assert_eq!(calendars[1].url, "https://caldav.example.test/cal/");
    }

    #[test]
    fn maps_http_statuses_to_calendar_errors() {
        let provider = CalDavProvider::new("https://caldav.example.test/", "u", "p").unwrap();
        assert!(matches!(
            provider.list_calendars(&Mock::new(vec![xml(401, "")])),
            Err(CalendarError::AuthExpired)
        ));
        assert!(matches!(
            provider.list_calendars(&Mock::new(vec![xml(403, "")])),
            Err(CalendarError::AccessDenied(_))
        ));
        for status in [404, 429, 500] {
            assert!(matches!(
                provider.list_calendars(&Mock::new(vec![xml(status, "")])),
                Err(CalendarError::Api(_))
            ));
        }
    }

    #[test]
    fn refuses_non_utf8_and_oversized_xml() {
        let provider = CalDavProvider::new("https://caldav.example.test/", "u", "p").unwrap();
        let invalid = HttpResponse {
            status: 207,
            headers: Vec::new(),
            body: vec![0xff],
        };
        assert!(matches!(
            provider.list_calendars(&Mock::new(vec![invalid])),
            Err(CalendarError::Http(_))
        ));
        let huge = HttpResponse {
            status: 207,
            headers: Vec::new(),
            body: vec![b'a'; MAX_XML_BYTES + 1],
        };
        assert!(matches!(
            provider.list_calendars(&Mock::new(vec![huge])),
            Err(CalendarError::TooLarge)
        ));
    }

    #[test]
    fn report_errors_and_dedups_events() {
        let provider = CalDavProvider::new("https://caldav.example.test/", "u", "p").unwrap();
        let calendar = CalDavCalendar {
            info: CalendarInfo {
                id: "cal".to_owned(),
                name: "Cal".to_owned(),
                color: None,
            },
            url: "https://caldav.example.test/cal/".to_owned(),
        };
        let invalid = xml(207, "<not xml");
        assert!(matches!(
            provider.fetch_calendar_events(&Mock::new(vec![invalid]), "a", &calendar, range()),
            Err(CalendarError::Parse(_))
        ));
        let empty = xml(
            207,
            "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
<d:response><d:propstat><d:prop><c:calendar-data>   </c:calendar-data></d:prop></d:propstat></d:response></d:multistatus>",
        );
        assert!(
            provider
                .fetch_calendar_events(&Mock::new(vec![empty]), "a", &calendar, range())
                .unwrap()
                .is_empty()
        );
        let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:dup\nSUMMARY:Once\nDTSTART:20261216T090000Z\nDURATION:PT15M\nEND:VEVENT\nEND:VCALENDAR";
        let duplicated = format!(
            "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
<d:response><d:propstat><d:prop><c:calendar-data>{ics}</c:calendar-data></d:prop></d:propstat></d:response>\
<d:response><d:propstat><d:prop><c:calendar-data>{ics}</c:calendar-data></d:prop></d:propstat></d:response></d:multistatus>"
        );
        let events = provider
            .fetch_calendar_events(
                &Mock::new(vec![xml(207, &duplicated)]),
                "a",
                &calendar,
                range(),
            )
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].uid, "dup");
    }

    #[test]
    fn formats_range_times_and_exposes_credentials() {
        assert_eq!(
            format_range_time("2026-12-16T10:00:00.5Z".parse().unwrap()),
            "20261216T100000Z"
        );
        let provider =
            CalDavProvider::new("https://caldav.example.test/", "user@example.test", "pw").unwrap();
        let credentials = provider.credentials();
        assert_eq!(credentials.username, "user@example.test");
        assert_eq!(credentials.password.as_str(), "pw");
        assert!(!format!("{credentials:?}").contains("pw"));
    }
}
