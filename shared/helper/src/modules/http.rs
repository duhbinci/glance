//! Small HTTPS client for the modules that ask a service on the internet.
//!
//! `rustls` is built without bundled roots in this crate, so the trust anchors come from
//! [`ca_bundle_paths`]: `SSL_CERT_FILE` / `CURL_CA_BUNDLE`, then the platform PEM bundle. A
//! computer without one (Windows without Git) uses Mozilla's roots from `webpki-roots`.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{HeaderMap, Request};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Whole request limit, covering connect, TLS and the body.
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// Largest response body accepted.
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Why there is no answer. Never contains a header or the URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum HttpError {
    #[error("request failed")]
    Unreachable,
    #[error("reply was too large")]
    TooLarge,
    #[error("URL is invalid")]
    InvalidUrl,
    #[error("secure connection failed")]
    Tls,
}

/// An answer of any status.
pub(super) struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(super) fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// Sends one request over HTTPS. Redirects are not followed.
pub(super) async fn send(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Reply, HttpError> {
    tokio::time::timeout(HTTP_TIMEOUT, send_inner(method, url, headers, body))
        .await
        .unwrap_or(Err(HttpError::Unreachable))
}

async fn send_inner(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Reply, HttpError> {
    let uri: hyper::Uri = url.parse().map_err(|_| HttpError::InvalidUrl)?;
    if uri.scheme_str() != Some("https") {
        return Err(HttpError::InvalidUrl);
    }
    let authority = uri.authority().ok_or(HttpError::InvalidUrl)?;
    let host = authority.host();
    let port = authority.port_u16().unwrap_or(443);
    let host_header = authority.as_str().to_owned();
    let connect_host = host.trim_start_matches('[').trim_end_matches(']');

    let tcp = TcpStream::connect((connect_host, port))
        .await
        .map_err(|_| HttpError::Unreachable)?;
    let server_name =
        ServerName::try_from(connect_host.to_owned()).map_err(|_| HttpError::InvalidUrl)?;
    let connector = TlsConnector::from(tls_config()?);
    let tls = connector
        .connect(server_name, tcp)
        .await
        .map_err(|_| HttpError::Tls)?;
    let io = TokioIo::new(tls);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|_| HttpError::Unreachable)?;
    let task = tokio::spawn(async move {
        let _ = connection.await;
    });
    let result = async {
        let path = uri
            .path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/");
        let payload = body.map_or_else(Bytes::new, Bytes::from);
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("Host", host_header)
            .header("User-Agent", "Glance-Helper");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        if !payload.is_empty() {
            builder = builder.header("Content-Type", "application/json");
        }
        let request = builder
            .body(Full::new(payload))
            .map_err(|_| HttpError::InvalidUrl)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| HttpError::Unreachable)?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        if let Some(length) =
            header(&headers, "content-length").and_then(|text| text.trim().parse::<usize>().ok())
            && length > MAX_BODY_BYTES
        {
            return Err(HttpError::TooLarge);
        }
        let mut incoming = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = incoming.frame().await {
            let frame = frame.map_err(|_| HttpError::Unreachable)?;
            if let Some(data) = frame.data_ref() {
                if bytes.len().saturating_add(data.len()) > MAX_BODY_BYTES {
                    return Err(HttpError::TooLarge);
                }
                bytes.extend_from_slice(data);
            }
        }
        Ok(Reply {
            status,
            headers,
            body: bytes,
        })
    }
    .await;
    task.abort();
    result
}

fn tls_config() -> Result<Arc<ClientConfig>, HttpError> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    let config = build_tls_config()?;
    // Cache only a successful build: a transient CA bundle failure must not stick for the
    // process lifetime. A concurrent first call may also win the set; both results are valid.
    let _ = CONFIG.set(Arc::clone(&config));
    Ok(config)
}

#[allow(deprecated)] // The ring provider is the only crypto backend enabled in this workspace.
fn build_tls_config() -> Result<Arc<ClientConfig>, HttpError> {
    let roots = root_store();
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| HttpError::Tls)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

fn root_store() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    for path in ca_bundle_paths() {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for der in pem_certificates(&text) {
            let _ = roots.add(der);
        }
    }
    if roots.is_empty() {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    roots
}

/// PEM bundles tried in order. Environment variables come first so a machine
/// without a system bundle can point at one.
fn ca_bundle_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for key in ["SSL_CERT_FILE", "CURL_CA_BUNDLE"] {
        if let Some(value) = std::env::var_os(key) {
            paths.push(PathBuf::from(value));
        }
    }
    #[cfg(target_os = "linux")]
    {
        for path in [
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
            "/etc/ssl/cert.pem",
        ] {
            paths.push(PathBuf::from(path));
        }
    }
    #[cfg(target_os = "macos")]
    {
        paths.push(PathBuf::from("/etc/ssl/cert.pem"));
    }
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(key) {
                let dir = PathBuf::from(dir);
                paths.push(dir.join("Git/mingw64/etc/ssl/certs/ca-bundle.crt"));
                paths.push(dir.join("Git/usr/ssl/certs/ca-bundle.crt"));
            }
        }
    }
    paths
}

/// Certificate blocks from a PEM bundle, decoded to DER.
fn pem_certificates(text: &str) -> Vec<CertificateDer<'static>> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(BEGIN) {
        let after = &rest[start + BEGIN.len()..];
        let Some(end) = after.find(END) else {
            break;
        };
        if let Some(der) = base64_decode(&after[..end])
            && !der.is_empty()
        {
            out.push(CertificateDer::from(der));
        }
        rest = &after[end + END.len()..];
    }
    out
}

/// Standard base64 with padding; whitespace is ignored.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_pem_decoding() {
        assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("aG Vs\nbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("!!"), None);
        let pem = "-----BEGIN CERTIFICATE-----\naGVsbG8=\n-----END CERTIFICATE-----\n";
        let certs = pem_certificates(pem);
        assert_eq!(certs.len(), 1);
        assert_eq!(certs[0].as_ref(), b"hello");
        assert!(pem_certificates("nothing here").is_empty());
    }

    #[test]
    fn base64_decoding_edge_cases() {
        assert_eq!(base64_decode(""), Some(Vec::new()));
        assert_eq!(base64_decode("aGVsbG8"), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("aGVsbG8=extra"), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("="), Some(Vec::new()));
        assert_eq!(base64_decode("a"), Some(Vec::new()));
        assert_eq!(base64_decode("é"), None);
    }

    #[test]
    fn header_values_must_be_utf8() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-bin",
            hyper::header::HeaderValue::from_bytes(b"\xff").unwrap(),
        );
        assert!(header(&headers, "x-bin").is_none());
        assert!(header(&headers, "missing").is_none());
        headers.insert("x-ok", "yes".parse().unwrap());
        assert_eq!(header(&headers, "x-ok"), Some("yes"));
    }
}
