//! Small HTTP/1.1 client used by calendar providers and mockable in tests.

use std::io::{self, Cursor, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::error::HttpError;

/// Largest response body accepted from any provider.
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 4;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const IO_TIMEOUT: Duration = Duration::from_secs(25);

/// A request sent to a calendar provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// HTTP method such as `GET`, `POST`, `PROPFIND` or `REPORT`.
    pub method: String,
    /// Absolute http or https URL.
    pub url: String,
    /// Header names and values, without Host or Content-Length.
    pub headers: Vec<(String, String)>,
    /// Request body.
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// Creates an empty GET request.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Creates a request with the given method and URL.
    pub fn new(method: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Adds a header.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Sets the body.
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Finds a header value, ignoring case.
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// A bounded HTTP response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Header names and values.
    pub headers: Vec<(String, String)>,
    /// Response body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Finds a header value, ignoring case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Decodes a UTF-8 response body, stripping a byte-order mark.
    pub fn text(&self) -> Result<String, HttpError> {
        let text = std::str::from_utf8(&self.body)
            .map_err(|_| HttpError::Protocol("response is not UTF-8"))?;
        Ok(text.trim_start_matches('\u{feff}').to_owned())
    }
}

/// Something that can send a request. Tests replace this with recorded responses.
pub trait HttpTransport {
    /// Sends one request and returns the response even for non-2xx statuses.
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError>;
}

/// Blocking HTTPS client with bundled roots. Call it from a worker thread.
pub struct BlockingHttpClient {
    tls: Arc<ClientConfig>,
}

impl BlockingHttpClient {
    /// Builds the TLS client configuration.
    #[allow(deprecated)] // The ring provider is the only bundled crypto backend; deprecation is only about post-quantum support.
    pub fn new() -> Result<Self, HttpError> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| HttpError::Tls("unsupported TLS protocol versions".to_owned()))?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Self { tls: Arc::new(tls) })
    }

    fn send_once(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
        let url = Url::parse(&request.url)?;
        if request.method.is_empty()
            || request.method.len() > 16
            || !request
                .method
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(HttpError::InvalidRequest("invalid method"));
        }
        if request.body.len() > MAX_REQUEST_BYTES {
            return Err(HttpError::TooLarge);
        }
        for (name, value) in &request.headers {
            validate_header(name, value)?;
        }
        let address = (url.host.as_str(), url.port)
            .to_socket_addrs()
            .map_err(|_| HttpError::Connect("cannot resolve host".to_owned()))?;
        let mut last_error = String::from("no addresses");
        let mut stream = None;
        for candidate in address {
            match TcpStream::connect_timeout(&candidate, CONNECT_TIMEOUT) {
                Ok(connection) => {
                    stream = Some(connection);
                    break;
                }
                Err(error) => last_error = error.to_string(),
            }
        }
        let stream = stream.ok_or(HttpError::Connect(last_error))?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

        let host_header = if url.default_port() {
            url.host.clone()
        } else {
            format!("{}:{}", url.host, url.port)
        };
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Glance/0.1\r\nAccept-Encoding: identity\r\nConnection: close\r\n",
            request.method, url.target, host_header
        );
        for (name, value) in &request.headers {
            if name.eq_ignore_ascii_case("host")
                || name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("connection")
            {
                continue;
            }
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        if !request.body.is_empty() || !matches!(request.method.as_str(), "GET" | "HEAD" | "DELETE")
        {
            head.push_str(&format!("Content-Length: {}\r\n", request.body.len()));
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&request.body);

        match url.scheme {
            Scheme::Http => {
                let mut plain = stream;
                plain.write_all(&bytes).map_err(|error| map_io(&error))?;
                plain.flush().map_err(|error| map_io(&error))?;
                read_response(&mut plain)
            }
            Scheme::Https => {
                let server_name = ServerName::try_from(url.host.clone())
                    .map_err(|_| HttpError::InvalidUrl("invalid host name"))?;
                let connection = ClientConnection::new(self.tls.clone(), server_name)
                    .map_err(|error| HttpError::Tls(error.to_string()))?;
                let mut tls = StreamOwned::new(connection, stream);
                tls.write_all(&bytes).map_err(|error| map_io(&error))?;
                tls.flush().map_err(|error| map_io(&error))?;
                read_response(&mut tls)
            }
        }
    }
}

impl HttpTransport for BlockingHttpClient {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
        let mut current = request.clone();
        for redirect in 0..=MAX_REDIRECTS {
            let response = self.send_once(&current)?;
            let redirect_status = matches!(response.status, 301 | 302 | 303 | 307 | 308);
            if !redirect_status {
                return Ok(response);
            }
            if redirect == MAX_REDIRECTS {
                return Err(HttpError::TooManyRedirects);
            }
            let location = response
                .header("location")
                .ok_or(HttpError::Protocol("redirect without location"))?;
            let next_url = resolve_location(&current.url, location)?;
            let old = Url::parse(&current.url)?;
            let new = Url::parse(&next_url)?;
            let same_host = old.host.eq_ignore_ascii_case(&new.host) && old.port == new.port;
            let switch_to_get = response.status == 303
                || (matches!(response.status, 301 | 302) && current.method == "POST");
            if switch_to_get {
                current.method = "GET".to_owned();
                current.body.clear();
            }
            current.url = next_url;
            current
                .headers
                .retain(|(name, _)| !name.eq_ignore_ascii_case("host"));
            if !same_host {
                current.headers.retain(|(name, _)| {
                    !name.eq_ignore_ascii_case("authorization")
                        && !name.eq_ignore_ascii_case("proxy-authorization")
                        && !name.eq_ignore_ascii_case("cookie")
                });
            }
        }
        Err(HttpError::TooManyRedirects)
    }
}

fn validate_header(name: &str, value: &str) -> Result<(), HttpError> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(HttpError::InvalidRequest("invalid header name"));
    }
    if value.len() > 8192 || value.bytes().any(|byte| byte == b'\r' || byte == b'\n') {
        return Err(HttpError::InvalidRequest("invalid header value"));
    }
    Ok(())
}

fn map_io(error: &io::Error) -> HttpError {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        HttpError::Timeout
    } else {
        HttpError::Connect(error.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Http,
    Https,
}

struct Url {
    scheme: Scheme,
    host: String,
    port: u16,
    target: String,
}

impl Url {
    fn parse(text: &str) -> Result<Self, HttpError> {
        if text.len() > 8192 || text.bytes().any(|byte| byte <= b' ' || byte == 0x7f) {
            return Err(HttpError::InvalidUrl("malformed URL"));
        }
        let (scheme, rest) = if let Some(rest) = text.strip_prefix("https://") {
            (Scheme::Https, rest)
        } else if let Some(rest) = text.strip_prefix("http://") {
            (Scheme::Http, rest)
        } else {
            return Err(HttpError::InvalidUrl("only http and https are supported"));
        };
        let (authority, target) = match rest.find(['/', '?', '#']) {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, "/"),
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        if authority.is_empty() {
            return Err(HttpError::InvalidUrl("missing host"));
        }
        let (host, port_text) = if let Some(stripped) = authority.strip_prefix('[') {
            let end = stripped
                .find(']')
                .ok_or(HttpError::InvalidUrl("invalid IPv6 host"))?;
            let host = &authority[..end + 2];
            let remainder = &authority[end + 2..];
            match remainder.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if remainder.is_empty() => (host, None),
                None => return Err(HttpError::InvalidUrl("invalid authority")),
            }
        } else if let Some((host, port)) = authority.rsplit_once(':') {
            (host, Some(port))
        } else {
            (authority, None)
        };
        if host.is_empty() || host.len() > 253 {
            return Err(HttpError::InvalidUrl("invalid host"));
        }
        if !host.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
        }) {
            return Err(HttpError::InvalidUrl("invalid host"));
        }
        let default_port = matches!(scheme, Scheme::Http) && port_text.is_none()
            || matches!(scheme, Scheme::Https) && port_text.is_none();
        let port = match port_text {
            Some(port) => port
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or(HttpError::InvalidUrl("invalid port"))?,
            None => {
                if matches!(scheme, Scheme::Http) {
                    80
                } else {
                    443
                }
            }
        };
        let _ = default_port;
        let target = match target.find('#') {
            Some(index) => &target[..index],
            None => target,
        };
        let target = if target.is_empty() {
            "/".to_owned()
        } else if target.starts_with('?') {
            format!("/{target}")
        } else {
            target.to_owned()
        };
        Ok(Self {
            scheme,
            host: host.to_owned(),
            port,
            target,
        })
    }

    fn default_port(&self) -> bool {
        (self.scheme == Scheme::Http && self.port == 80)
            || (self.scheme == Scheme::Https && self.port == 443)
    }
}

fn resolve_location(current: &str, location: &str) -> Result<String, HttpError> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_owned());
    }
    let url = Url::parse(current)?;
    let scheme = match url.scheme {
        Scheme::Http => "http",
        Scheme::Https => "https",
    };
    if let Some(rest) = location.strip_prefix("//") {
        return Ok(format!("{scheme}://{rest}"));
    }
    let port = if url.default_port() {
        String::new()
    } else {
        format!(":{}", url.port)
    };
    if location.starts_with('/') {
        return Ok(format!("{scheme}://{}{port}{location}", url.host));
    }
    let base_path = url.target.split('?').next().unwrap_or("/");
    let directory = match base_path.rfind('/') {
        Some(index) => &base_path[..=index],
        None => "/",
    };
    Ok(format!(
        "{scheme}://{}{port}{directory}{location}",
        url.host
    ))
}

fn read_response<R: Read>(reader: &mut R) -> Result<HttpResponse, HttpError> {
    let mut head_bytes = Vec::new();
    let mut found = None;
    let mut chunk = [0u8; 4096];
    while found.is_none() {
        let count = reader.read(&mut chunk).map_err(|error| map_io(&error))?;
        if count == 0 {
            return Err(HttpError::Protocol("connection closed before headers"));
        }
        head_bytes.extend_from_slice(&chunk[..count]);
        found = head_bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n");
        if found.is_none() && head_bytes.len() > MAX_HEADER_BYTES {
            return Err(HttpError::Protocol("response headers too large"));
        }
    }
    let end = found.ok_or(HttpError::Protocol("missing header terminator"))?;
    let header_text = std::str::from_utf8(&head_bytes[..end])
        .map_err(|_| HttpError::Protocol("response headers are not UTF-8"))?;
    let mut lines = header_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or(HttpError::Protocol("missing status line"))?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(HttpError::Protocol("unsupported HTTP version"));
    }
    let status = parts
        .next()
        .ok_or(HttpError::Protocol("missing status code"))?
        .parse::<u16>()
        .map_err(|_| HttpError::Protocol("invalid status code"))?;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(HttpError::Protocol("malformed header"))?;
        if headers.len() >= 128 {
            return Err(HttpError::Protocol("too many response headers"));
        }
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    let leftover = head_bytes[end + 4..].to_vec();
    let mut body_reader = Cursor::new(leftover).chain(reader);
    let chunked = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
    });
    let content_length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| {
            value
                .parse::<usize>()
                .map_err(|_| HttpError::Protocol("invalid content length"))
        })
        .transpose()?;
    let no_body = status == 204 || status == 304 || (100..200).contains(&status);
    let body = if no_body {
        Vec::new()
    } else if chunked {
        read_chunked(&mut body_reader)?
    } else if let Some(length) = content_length {
        if length > MAX_RESPONSE_BYTES {
            return Err(HttpError::TooLarge);
        }
        let mut body = vec![0u8; length];
        body_reader
            .read_exact(&mut body)
            .map_err(|error| map_io(&error))?;
        body
    } else {
        let mut body = Vec::new();
        let mut limited = body_reader.take((MAX_RESPONSE_BYTES + 1) as u64);
        limited
            .read_to_end(&mut body)
            .map_err(|error| map_io(&error))?;
        if body.len() > MAX_RESPONSE_BYTES {
            return Err(HttpError::TooLarge);
        }
        body
    };
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

fn read_chunked<R: Read>(reader: &mut R) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    loop {
        let line = read_crlf(reader, 1024)?;
        let size_text = std::str::from_utf8(&line)
            .map_err(|_| HttpError::Protocol("invalid chunk size"))?
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| HttpError::Protocol("invalid chunk size"))?;
        if size == 0 {
            // Consume trailers up to the blank line, bounded.
            for _ in 0..64 {
                let trailer = read_crlf(reader, 8192)?;
                if trailer.is_empty() {
                    return Ok(body);
                }
            }
            return Err(HttpError::Protocol("too many trailers"));
        }
        if body.len().saturating_add(size) > MAX_RESPONSE_BYTES {
            return Err(HttpError::TooLarge);
        }
        let mut chunk = vec![0u8; size];
        reader
            .read_exact(&mut chunk)
            .map_err(|error| map_io(&error))?;
        body.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|error| map_io(&error))?;
        if &crlf != b"\r\n" {
            return Err(HttpError::Protocol("bad chunk terminator"));
        }
    }
}

fn read_crlf<R: Read>(reader: &mut R, max: usize) -> Result<Vec<u8>, HttpError> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        reader
            .read_exact(&mut byte)
            .map_err(|error| map_io(&error))?;
        if byte[0] == b'\n' {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(line);
        }
        if line.len() >= max {
            return Err(HttpError::Protocol("line too long"));
        }
        line.push(byte[0]);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls_and_resolves_redirects() {
        let url = Url::parse("https://caldav.icloud.com:443/123/calendars/?a=1#frag").unwrap();
        assert_eq!(url.scheme, Scheme::Https);
        assert_eq!(url.host, "caldav.icloud.com");
        assert_eq!(url.port, 443);
        assert!(url.default_port());
        assert_eq!(url.target, "/123/calendars/?a=1");
        assert!(Url::parse("file:///etc/passwd").is_err());
        assert!(Url::parse("https://bad host/").is_err());
        assert_eq!(
            resolve_location("https://example.test/a/b?x=1", "../c").unwrap(),
            "https://example.test/a/../c"
        );
        assert_eq!(
            resolve_location("https://example.test/a", "/next").unwrap(),
            "https://example.test/next"
        );
    }

    #[test]
    fn reads_chunked_responses() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        let mut reader = Cursor::new(raw.to_vec());
        let response = read_response(&mut reader).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.text().unwrap(), "Wikipedia");
    }

    #[test]
    fn refuses_oversized_content_length() {
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            MAX_RESPONSE_BYTES + 1
        );
        let mut reader = Cursor::new(raw.into_bytes());
        assert!(matches!(
            read_response(&mut reader),
            Err(HttpError::TooLarge)
        ));
    }

    #[test]
    fn validates_header_injection() {
        assert!(validate_header("Authorization", "Bearer ok").is_ok());
        assert!(validate_header("X-Test", "evil\r\nInjected: 1").is_err());
        assert!(validate_header("Bad Name", "x").is_err());
    }

    #[test]
    fn request_and_response_helpers_find_headers_case_insensitively() {
        let request = HttpRequest::new("REPORT", "https://example.test/")
            .header("Authorization", "Bearer x")
            .header("accept", "text/xml")
            .body(b"<x/>".to_vec());
        assert_eq!(request.header_value("AUTHORIZATION"), Some("Bearer x"));
        assert_eq!(request.header_value("Accept"), Some("text/xml"));
        assert_eq!(request.header_value("missing"), None);
        assert_eq!(request.body, b"<x/>");
        let get = HttpRequest::get("http://example.test/");
        assert_eq!(get.method, "GET");
        assert!(get.headers.is_empty());
        let response = HttpResponse {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: vec![0xef, 0xbb, 0xbf, b'{', b'}'],
        };
        assert_eq!(response.header("content-type"), Some("application/json"));
        assert_eq!(response.text().unwrap(), "{}");
        let invalid = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: vec![0xff],
        };
        assert!(invalid.text().is_err());
    }

    #[test]
    fn parses_url_variants() {
        let url = Url::parse("http://example.test?x=1").unwrap();
        assert_eq!(url.scheme, Scheme::Http);
        assert_eq!(url.host, "example.test");
        assert_eq!(url.port, 80);
        assert_eq!(url.target, "/?x=1");
        assert!(url.default_port());
        let url = Url::parse("http://example.test:8080/a/b#frag").unwrap();
        assert_eq!(url.port, 8080);
        assert!(!url.default_port());
        assert_eq!(url.target, "/a/b");
        let url = Url::parse("https://user:pass@example.test/").unwrap();
        assert_eq!(url.host, "example.test");
        assert_eq!(url.port, 443);
        let url = Url::parse("http://[::1]:8080/x").unwrap();
        assert_eq!(url.host, "[::1]");
        assert_eq!(url.port, 8080);
        assert_eq!(Url::parse("http://[::1]/").unwrap().port, 80);
        assert!(Url::parse("http://[::1").is_err());
        assert!(Url::parse("http://host:0/").is_err());
        assert!(Url::parse("http://host:notaport/").is_err());
        assert!(Url::parse("http://user@:80/").is_err());
        assert!(Url::parse("http://ho st/").is_err());
        assert!(Url::parse(&format!("https://example.test/{}", "a".repeat(8192))).is_err());
    }

    #[test]
    fn resolves_relative_locations() {
        assert_eq!(
            resolve_location("https://example.test", "//cdn.test/x").unwrap(),
            "https://cdn.test/x"
        );
        assert_eq!(
            resolve_location("http://example.test:8080/a/b", "c").unwrap(),
            "http://example.test:8080/a/c"
        );
        assert_eq!(
            resolve_location("https://example.test/a/b?q=1", "c").unwrap(),
            "https://example.test/a/c"
        );
        assert_eq!(
            resolve_location("https://example.test", "next").unwrap(),
            "https://example.test/next"
        );
        assert_eq!(
            resolve_location("https://example.test/a", "http://other.test/x").unwrap(),
            "http://other.test/x"
        );
    }

    fn read(raw: &[u8]) -> Result<HttpResponse, HttpError> {
        read_response(&mut Cursor::new(raw.to_vec()))
    }

    #[test]
    fn reads_content_length_and_bodyless_responses() {
        let response =
            read(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Test: yes\r\n\r\nhello").unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.header("x-test"), Some("yes"));
        assert_eq!(response.text().unwrap(), "hello");
        // Extra bytes after the declared length are ignored.
        let response = read(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokextra").unwrap();
        assert_eq!(response.body, b"ok");
        // Responses without a length read until EOF.
        let response = read(b"HTTP/1.1 200 OK\r\n\r\nrest").unwrap();
        assert_eq!(response.body, b"rest");
        // 204 has no body even with a length.
        let response = read(b"HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\n").unwrap();
        assert!(response.body.is_empty());
    }

    #[test]
    fn rejects_malformed_responses() {
        assert!(matches!(
            read(b""),
            Err(HttpError::Protocol("connection closed before headers"))
        ));
        assert!(matches!(
            read(b"garbage"),
            Err(HttpError::Protocol("connection closed before headers"))
        ));
        assert!(matches!(
            read(b"HTTP/1.1 200 OK\r\nBadHeader\r\n\r\n"),
            Err(HttpError::Protocol("malformed header"))
        ));
        assert!(matches!(
            read(b"HTTP/2 200 OK\r\n\r\n"),
            Err(HttpError::Protocol("unsupported HTTP version"))
        ));
        assert!(matches!(
            read(b"HTTP/1.1\r\n\r\n"),
            Err(HttpError::Protocol("missing status code"))
        ));
        assert!(matches!(
            read(b"HTTP/1.1 abc OK\r\n\r\n"),
            Err(HttpError::Protocol("invalid status code"))
        ));
        assert!(matches!(
            read(b"HTTP/1.1 200 OK\r\nContent-Length: nope\r\n\r\n"),
            Err(HttpError::Protocol("invalid content length"))
        ));
        assert!(read(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab").is_err());
        let mut not_utf8 = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
        not_utf8.push(0xff);
        not_utf8.extend_from_slice(b"\r\n\r\n");
        assert!(matches!(
            read(&not_utf8),
            Err(HttpError::Protocol("response headers are not UTF-8"))
        ));
        let mut too_many = String::from("HTTP/1.1 200 OK\r\n");
        for index in 0..129 {
            too_many.push_str(&format!("X-{index}: v\r\n"));
        }
        too_many.push_str("\r\n");
        assert!(matches!(
            read(too_many.as_bytes()),
            Err(HttpError::Protocol("too many response headers"))
        ));
        let mut oversized_headers = b"HTTP/1.1 200 OK\r\n".to_vec();
        oversized_headers.extend(std::iter::repeat_n(b'a', MAX_HEADER_BYTES + 1));
        assert!(matches!(
            read(&oversized_headers),
            Err(HttpError::Protocol("response headers too large"))
        ));
    }

    #[test]
    fn rejects_bad_chunked_bodies() {
        let make = |body: &str| {
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{body}").into_bytes()
        };
        assert!(matches!(
            read(&make("zz\r\n")),
            Err(HttpError::Protocol("invalid chunk size"))
        ));
        assert!(matches!(
            read(&make("2\r\nabXX")),
            Err(HttpError::Protocol("bad chunk terminator"))
        ));
        assert!(read(&make("2\r\nab")).is_err());
        let too_large = format!("{:x}\r\n", MAX_RESPONSE_BYTES + 1);
        assert!(matches!(read(&make(&too_large)), Err(HttpError::TooLarge)));
        let too_long_line = format!("{}\r\n", "a".repeat(1025));
        assert!(matches!(
            read(&make(&too_long_line)),
            Err(HttpError::Protocol("line too long"))
        ));
        // Trailers are consumed until the blank line.
        let response = read(&make("1\r\na\r\n0\r\nX-Trailer: 1\r\n\r\n")).unwrap();
        assert_eq!(response.body, b"a");
    }

    #[test]
    fn maps_timeout_io_errors() {
        let timeout = io::Error::new(io::ErrorKind::TimedOut, "slow");
        assert!(matches!(map_io(&timeout), HttpError::Timeout));
        let would_block = io::Error::new(io::ErrorKind::WouldBlock, "busy");
        assert!(matches!(map_io(&would_block), HttpError::Timeout));
        let refused = io::Error::new(io::ErrorKind::ConnectionRefused, "no");
        assert!(matches!(map_io(&refused), HttpError::Connect(_)));
    }
}
