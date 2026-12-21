//! Microsoft PKCE sign-in and read-only Microsoft Graph calendar access.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CalendarError;
use crate::http::{HttpRequest, HttpTransport};
use crate::ics::extract_meeting_link;
use crate::model::{CalendarInfo, Event, EventStatus, TimeRange};
use crate::secret::SecretString;

const AUTHORITY_HOST: &str = "https://login.microsoftonline.com";
const GRAPH_HOST: &str = "https://graph.microsoft.com/v1.0";
/// Read-only calendar and profile scopes.
pub const MICROSOFT_SCOPES: &str = "offline_access Calendars.Read User.Read";
const MAX_GRAPH_PAGES: usize = 50;
const MAX_GRAPH_EVENTS: usize = 20_000;

/// Configuration for one Microsoft sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicrosoftConfig {
    /// Public application client id.
    pub client_id: String,
    /// Tenant id, domain or `common`.
    pub tenant: String,
    /// Redirect URI registered on the app.
    pub redirect_uri: String,
}

impl MicrosoftConfig {
    /// Builds a configuration, refusing empty fields and control characters.
    pub fn new(
        client_id: impl Into<String>,
        tenant: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Result<Self, CalendarError> {
        let client_id = client_id.into().trim().to_owned();
        let tenant = tenant.into().trim().to_owned();
        let redirect_uri = redirect_uri.into().trim().to_owned();
        if client_id.is_empty() || client_id.len() > 128 || client_id.chars().any(char::is_control)
        {
            return Err(CalendarError::MissingSetting(
                "Microsoft app id is missing; add it in settings",
            ));
        }
        if tenant.is_empty() || tenant.len() > 128 || tenant.chars().any(char::is_control) {
            return Err(CalendarError::MissingSetting("Microsoft tenant is missing"));
        }
        if redirect_uri.is_empty()
            || redirect_uri.len() > 2048
            || redirect_uri.chars().any(char::is_control)
        {
            return Err(CalendarError::MissingSetting(
                "Microsoft redirect URI is missing",
            ));
        }
        Ok(Self {
            client_id,
            tenant,
            redirect_uri,
        })
    }

    fn authorize_endpoint(&self) -> String {
        format!(
            "{AUTHORITY_HOST}/{}/oauth2/v2.0/authorize",
            encode(&self.tenant)
        )
    }

    fn token_endpoint(&self) -> String {
        format!(
            "{AUTHORITY_HOST}/{}/oauth2/v2.0/token",
            encode(&self.tenant)
        )
    }
}

/// PKCE verifier, challenge and OAuth state.
#[derive(Clone)]
pub struct Pkce {
    verifier: SecretString,
    challenge: String,
    state: String,
}

impl fmt::Debug for Pkce {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pkce")
            .field("challenge", &self.challenge)
            .finish_non_exhaustive()
    }
}

impl Pkce {
    /// Generates a new random verifier and state.
    pub fn generate() -> Result<Self, CalendarError> {
        let mut verifier = [0u8; 32];
        getrandom::fill(&mut verifier)
            .map_err(|_| CalendarError::Storage("random source unavailable".to_owned()))?;
        let mut state_bytes = [0u8; 16];
        getrandom::fill(&mut state_bytes)
            .map_err(|_| CalendarError::Storage("random source unavailable".to_owned()))?;
        let verifier_text = URL_SAFE_NO_PAD.encode(verifier);
        let state = URL_SAFE_NO_PAD.encode(state_bytes);
        Ok(Self {
            challenge: challenge_for(&verifier_text),
            verifier: SecretString::new(verifier_text),
            state,
        })
    }

    /// Builds deterministic PKCE values for tests and recorded fixtures.
    pub fn from_verifier(
        verifier: impl Into<String>,
        state: impl Into<String>,
    ) -> Result<Self, CalendarError> {
        let verifier = verifier.into();
        if !(43..=128).contains(&verifier.len())
            || !verifier.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
            })
        {
            return Err(CalendarError::SignInFailed(
                "PKCE verifier has an invalid length or characters".to_owned(),
            ));
        }
        let state = state.into();
        if state.is_empty() || state.len() > 128 || state.chars().any(char::is_control) {
            return Err(CalendarError::SignInFailed(
                "OAuth state is invalid".to_owned(),
            ));
        }
        Ok(Self {
            challenge: challenge_for(&verifier),
            verifier: SecretString::new(verifier),
            state,
        })
    }

    /// S256 code challenge sent to the authorization endpoint.
    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    /// Opaque state value checked on the redirect.
    pub fn state(&self) -> &str {
        &self.state
    }
}

/// S256 challenge for a verifier string.
pub fn challenge_for(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Builds the browser authorization URL for Microsoft sign-in.
pub fn authorize_url(config: &MicrosoftConfig, pkce: &Pkce, login_hint: Option<&str>) -> String {
    let mut url = format!(
        "{}?client_id={}&response_type=code&redirect_uri={}&response_mode=query&scope={}&state={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        config.authorize_endpoint(),
        encode(&config.client_id),
        encode(&config.redirect_uri),
        encode(MICROSOFT_SCOPES),
        encode(pkce.state()),
        encode(pkce.challenge()),
    );
    if let Some(hint) = login_hint.filter(|hint| !hint.trim().is_empty()) {
        url.push_str("&login_hint=");
        url.push_str(&encode(hint.trim()));
    }
    url
}

/// Authorization code extracted from the redirect URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthCode {
    /// One-time authorization code.
    pub code: SecretString,
}

/// Checks the redirect URL's state and extracts its authorization code.
pub fn parse_redirect(redirect_url: &str, expected_state: &str) -> Result<AuthCode, CalendarError> {
    if redirect_url.len() > 8192 {
        return Err(CalendarError::SignInFailed(
            "redirect URL is too long".to_owned(),
        ));
    }
    let query = redirect_url
        .split_once('?')
        .map(|(_, query)| query.split('#').next().unwrap_or(query))
        .ok_or_else(|| CalendarError::SignInFailed("redirect has no parameters".to_owned()))?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let value = percent_encoding::percent_decode_str(value)
            .decode_utf8()
            .map_err(|_| CalendarError::SignInFailed("redirect encoding is invalid".to_owned()))?
            .into_owned();
        match key {
            "code" => code = Some(value),
            "state" => state = Some(value),
            "error" => {
                error = Some(
                    value
                        .chars()
                        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
                        .take(64)
                        .collect::<String>(),
                )
            }
            _ => {}
        }
    }
    if let Some(error) = error {
        return Err(CalendarError::SignInFailed(format!(
            "provider refused sign-in: {error}"
        )));
    }
    if state.as_deref() != Some(expected_state) {
        return Err(CalendarError::SignInFailed(
            "sign-in state did not match".to_owned(),
        ));
    }
    let code =
        code.ok_or_else(|| CalendarError::SignInFailed("redirect has no code".to_owned()))?;
    if code.is_empty() || code.len() > 4096 {
        return Err(CalendarError::SignInFailed(
            "authorization code is invalid".to_owned(),
        ));
    }
    Ok(AuthCode {
        code: SecretString::new(code),
    })
}

/// OAuth tokens kept only in the platform credential vault.
#[derive(Clone)]
pub struct OAuthTokens {
    access_token: SecretString,
    refresh_token: Option<SecretString>,
    expires_at: Timestamp,
}

impl fmt::Debug for OAuthTokens {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OAuthTokens")
            .field("expires_at", &self.expires_at)
            .field("has_refresh_token", &self.refresh_token.is_some())
            .finish_non_exhaustive()
    }
}

impl OAuthTokens {
    /// Access token for Graph requests.
    pub fn access_token(&self) -> &str {
        self.access_token.as_str()
    }

    /// Refresh token, when the provider returned one.
    pub fn refresh_token(&self) -> Option<&str> {
        self.refresh_token.as_ref().map(SecretString::as_str)
    }

    /// Expiry instant.
    pub fn expires_at(&self) -> Timestamp {
        self.expires_at
    }

    /// True when the token should be refreshed.
    pub fn is_expired(&self, now: Timestamp) -> bool {
        self.expires_at <= now
    }

    /// Serializes tokens for the encrypted credential vault.
    pub fn to_vault_json(&self) -> Result<String, CalendarError> {
        let payload = VaultTokens {
            access_token: self.access_token.as_str().to_owned(),
            refresh_token: self
                .refresh_token
                .as_ref()
                .map(|token| token.as_str().to_owned()),
            expires_at: self.expires_at.to_string(),
        };
        serde_json::to_string(&payload)
            .map_err(|_| CalendarError::Storage("cannot encode OAuth tokens".to_owned()))
    }

    /// Restores tokens from the credential vault.
    pub fn from_vault_json(text: &str) -> Result<Self, CalendarError> {
        if text.len() > 32 * 1024 {
            return Err(CalendarError::Storage(
                "stored tokens are too large".to_owned(),
            ));
        }
        let payload: VaultTokens = serde_json::from_str(text)
            .map_err(|_| CalendarError::Storage("stored tokens are invalid".to_owned()))?;
        let expires_at = payload
            .expires_at
            .parse::<Timestamp>()
            .map_err(|_| CalendarError::Storage("stored token expiry is invalid".to_owned()))?;
        Ok(Self {
            access_token: SecretString::new(payload.access_token),
            refresh_token: payload.refresh_token.map(SecretString::new),
            expires_at,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct VaultTokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: String,
}

/// Exchanges an authorization code for tokens.
pub fn exchange_code(
    transport: &dyn HttpTransport,
    config: &MicrosoftConfig,
    pkce: &Pkce,
    code: &str,
    now: Timestamp,
) -> Result<OAuthTokens, CalendarError> {
    let body = format!(
        "client_id={}&grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}&scope={}",
        encode(&config.client_id),
        encode(code),
        encode(&config.redirect_uri),
        encode(pkce.verifier.as_str()),
        encode(MICROSOFT_SCOPES),
    );
    token_request(transport, config, body, now, false)
}

/// Refreshes an expired access token.
pub fn refresh_tokens(
    transport: &dyn HttpTransport,
    config: &MicrosoftConfig,
    refresh_token: &str,
    now: Timestamp,
) -> Result<OAuthTokens, CalendarError> {
    if refresh_token.is_empty() || refresh_token.len() > 8192 {
        return Err(CalendarError::AuthExpired);
    }
    let body = format!(
        "client_id={}&grant_type=refresh_token&refresh_token={}&redirect_uri={}&scope={}",
        encode(&config.client_id),
        encode(refresh_token),
        encode(&config.redirect_uri),
        encode(MICROSOFT_SCOPES),
    );
    token_request(transport, config, body, now, true)
}

fn token_request(
    transport: &dyn HttpTransport,
    config: &MicrosoftConfig,
    body: String,
    now: Timestamp,
    is_refresh: bool,
) -> Result<OAuthTokens, CalendarError> {
    let request = HttpRequest::new("POST", config.token_endpoint())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(body.into_bytes());
    let response = transport.send(&request)?;
    if !(200..300).contains(&response.status) {
        let error_code = response_error_code(&response.body);
        return match response.status {
            400 | 401 if is_refresh => Err(CalendarError::AuthExpired),
            400 | 401 => Err(CalendarError::SignInFailed(format!(
                "provider rejected sign-in{}",
                error_code
                    .map(|code| format!(" ({code})"))
                    .unwrap_or_default()
            ))),
            403 => Err(CalendarError::AccessDenied(
                "organization refused calendar access; an ICS link may work instead".to_owned(),
            )),
            429 => Err(CalendarError::Api(
                "Microsoft rate limit reached".to_owned(),
            )),
            other => Err(CalendarError::Api(format!(
                "Microsoft sign-in returned HTTP {other}"
            ))),
        };
    }
    let text = response.text()?;
    if text.len() > 64 * 1024 {
        return Err(CalendarError::TooLarge);
    }
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| CalendarError::Parse("token response is not JSON".to_owned()))?;
    let access_token = value
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty() && token.len() <= 16_384)
        .ok_or_else(|| CalendarError::Parse("token response has no access_token".to_owned()))?;
    let refresh_token = value
        .get("refresh_token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty() && token.len() <= 16_384)
        .map(SecretString::new);
    let expires_in = value
        .get("expires_in")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(3600)
        .clamp(60, 7 * 86_400);
    let expires_at = now
        .checked_add(i64::try_from(expires_in).unwrap_or(3600).seconds())
        .map_err(|_| CalendarError::Parse("token expiry is out of range".to_owned()))?;
    Ok(OAuthTokens {
        access_token: SecretString::new(access_token.to_owned()),
        refresh_token,
        expires_at,
    })
}

fn response_error_code(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let code = value.get("error")?.as_str()?;
    let safe: String = code
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .take(64)
        .collect();
    (!safe.is_empty()).then_some(safe)
}

/// Profile shown as the account label after sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphProfile {
    /// Display name, if given.
    pub display_name: Option<String>,
    /// Email or user principal name.
    pub email: Option<String>,
}

/// Reads the signed-in user's profile.
pub fn fetch_profile(
    transport: &dyn HttpTransport,
    access_token: &str,
) -> Result<GraphProfile, CalendarError> {
    let request = HttpRequest::get(format!(
        "{GRAPH_HOST}/me?$select=displayName,userPrincipalName,mail"
    ))
    .header("Authorization", format!("Bearer {access_token}"))
    .header("Accept", "application/json");
    let response = transport.send(&request)?;
    check_graph_status(&response)?;
    let value = parse_json(&response)?;
    let display_name = value
        .get("displayName")
        .and_then(serde_json::Value::as_str)
        .map(|text| text.chars().take(128).collect::<String>());
    let email = value
        .get("mail")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            value
                .get("userPrincipalName")
                .and_then(serde_json::Value::as_str)
        })
        .map(|text| text.chars().take(254).collect::<String>());
    Ok(GraphProfile {
        display_name,
        email,
    })
}

/// Lists the user's Graph calendars.
pub fn list_calendars(
    transport: &dyn HttpTransport,
    access_token: &str,
) -> Result<Vec<CalendarInfo>, CalendarError> {
    let request = HttpRequest::get(format!(
        "{GRAPH_HOST}/me/calendars?$select=id,name,hexColor,color&$top=200"
    ))
    .header("Authorization", format!("Bearer {access_token}"))
    .header("Accept", "application/json");
    let response = transport.send(&request)?;
    check_graph_status(&response)?;
    let value = parse_json(&response)?;
    let items = value
        .get("value")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| CalendarError::Parse("calendar list has no value array".to_owned()))?;
    if items.len() > 512 {
        return Err(CalendarError::TooLarge);
    }
    let mut calendars = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if id.is_empty() || id.len() > 512 {
            continue;
        }
        let name = item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Calendar");
        let color = item
            .get("hexColor")
            .and_then(serde_json::Value::as_str)
            .filter(|color| {
                color.len() == 7
                    && color.starts_with('#')
                    && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .map(str::to_owned);
        calendars.push(CalendarInfo {
            id: id.to_owned(),
            name: name.chars().take(256).collect(),
            color,
        });
    }
    Ok(calendars)
}

/// Fetches expanded events from one Graph calendar view.
pub fn fetch_events(
    transport: &dyn HttpTransport,
    access_token: &str,
    account_id: &str,
    calendar_id: &str,
    range: TimeRange,
) -> Result<Vec<Event>, CalendarError> {
    let select = "id,iCalUId,subject,start,end,isAllDay,location,onlineMeetingUrl,webLink,isCancelled,responseStatus,bodyPreview";
    let mut url = format!(
        "{GRAPH_HOST}/me/calendars/{}/calendarView?startDateTime={}&endDateTime={}&$select={}&$top=250",
        encode(calendar_id),
        encode(&format_timestamp(range.start)),
        encode(&format_timestamp(range.end)),
        encode(select),
    );
    let mut events = Vec::new();
    for _ in 0..MAX_GRAPH_PAGES {
        let request = HttpRequest::get(url.clone())
            .header("Authorization", format!("Bearer {access_token}"))
            .header("Accept", "application/json")
            .header("Prefer", "outlook.timezone=\"UTC\", odata.maxpagesize=250");
        let response = transport.send(&request)?;
        check_graph_status(&response)?;
        let value = parse_json(&response)?;
        let items = value
            .get("value")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| CalendarError::Parse("calendar view has no value array".to_owned()))?;
        if events.len() + items.len() > MAX_GRAPH_EVENTS {
            return Err(CalendarError::TooLarge);
        }
        for item in items {
            if let Some(event) = parse_graph_event(item, account_id, calendar_id)?
                && range.overlaps(event.start, event.end)
            {
                events.push(event);
            }
        }
        let next = value
            .get("@odata.nextLink")
            .and_then(serde_json::Value::as_str);
        match next {
            Some(next) if next.starts_with("https://graph.microsoft.com/") => {
                url = next.to_owned();
            }
            Some(_) => {
                return Err(CalendarError::Api(
                    "Graph returned a next page link for another host".to_owned(),
                ));
            }
            None => return Ok(events),
        }
    }
    Err(CalendarError::TooLarge)
}

fn check_graph_status(response: &crate::http::HttpResponse) -> Result<(), CalendarError> {
    match response.status {
        200..=299 => Ok(()),
        401 => Err(CalendarError::AuthExpired),
        403 => Err(CalendarError::AccessDenied(
            "organization refused calendar access; an ICS link may work instead".to_owned(),
        )),
        404 => Err(CalendarError::Api(
            "Microsoft calendar was not found".to_owned(),
        )),
        410 => Err(CalendarError::AuthExpired),
        429 => Err(CalendarError::Api(
            "Microsoft Graph rate limit reached".to_owned(),
        )),
        other => {
            let code = response_error_code(&response.body);
            Err(CalendarError::Api(format!(
                "Microsoft Graph returned HTTP {other}{}",
                code.map(|code| format!(" ({code})")).unwrap_or_default()
            )))
        }
    }
}

fn parse_json(response: &crate::http::HttpResponse) -> Result<serde_json::Value, CalendarError> {
    let text = response.text()?;
    if text.len() > 8 * 1024 * 1024 {
        return Err(CalendarError::TooLarge);
    }
    serde_json::from_str(&text)
        .map_err(|_| CalendarError::Parse("Microsoft Graph response is not valid JSON".to_owned()))
}

fn parse_graph_event(
    item: &serde_json::Value,
    account_id: &str,
    calendar_id: &str,
) -> Result<Option<Event>, CalendarError> {
    let Some(id) = item.get("id").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    let start_value = item
        .get("start")
        .ok_or_else(|| CalendarError::Parse("Graph event has no start".to_owned()))?;
    let end_value = item
        .get("end")
        .ok_or_else(|| CalendarError::Parse("Graph event has no end".to_owned()))?;
    let start = parse_graph_time(start_value)?;
    let end = parse_graph_time(end_value)?;
    if end < start {
        return Err(CalendarError::Parse(
            "Graph event ends before it starts".to_owned(),
        ));
    }
    let all_day = item
        .get("isAllDay")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let cancelled = item
        .get("isCancelled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let response_status = item
        .get("responseStatus")
        .and_then(|status| status.get("response"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("accepted");
    let status = if cancelled {
        EventStatus::Cancelled
    } else {
        match response_status.to_ascii_lowercase().as_str() {
            "declined" => EventStatus::Declined,
            "tentativelyaccepted" | "tentative" => EventStatus::Tentative,
            _ => EventStatus::Accepted,
        }
    };
    let title = item
        .get("subject")
        .and_then(serde_json::Value::as_str)
        .map(|text| text.chars().take(1024).collect::<String>())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "(No title)".to_owned());
    let location = item
        .get("location")
        .and_then(|location| location.get("displayName"))
        .and_then(serde_json::Value::as_str)
        .map(|text| text.chars().take(1024).collect::<String>())
        .filter(|text| !text.trim().is_empty());
    let online = item
        .get("onlineMeetingUrl")
        .and_then(serde_json::Value::as_str)
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
        .map(|url| url.chars().take(2048).collect::<String>());
    let body_preview = item
        .get("bodyPreview")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let meeting_link = online.or_else(|| {
        extract_meeting_link("", location.as_deref().unwrap_or_default(), body_preview)
    });
    let uid = item
        .get("iCalUId")
        .and_then(serde_json::Value::as_str)
        .filter(|uid| !uid.trim().is_empty())
        .unwrap_or(id);
    if uid.is_empty() || uid.len() > 512 {
        return Ok(None);
    }
    Ok(Some(Event {
        uid: uid.chars().take(512).collect(),
        account_id: account_id.to_owned(),
        calendar_id: calendar_id.to_owned(),
        title,
        start,
        end,
        all_day,
        location,
        meeting_link,
        status,
    }))
}

fn parse_graph_time(value: &serde_json::Value) -> Result<Timestamp, CalendarError> {
    let text = value
        .get("dateTime")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| CalendarError::Parse("Graph time has no dateTime".to_owned()))?;
    let zone = value
        .get("timeZone")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("UTC");
    parse_graph_datetime(text, zone)
}

fn parse_graph_datetime(text: &str, zone: &str) -> Result<Timestamp, CalendarError> {
    let text = text.trim();
    if text.len() > 64 {
        return Err(CalendarError::Parse(
            "Graph datetime is too long".to_owned(),
        ));
    }
    let normalized = normalize_rfc3339(text);
    if let Ok(timestamp) = normalized.parse::<Timestamp>() {
        return Ok(timestamp);
    }
    if text.len() < 19 || text.as_bytes()[10] != b'T' {
        return Err(CalendarError::Parse(
            "Graph datetime is malformed".to_owned(),
        ));
    }
    let date = Date::new(
        parse_year(text, 0, 4)?,
        parse_num(text, 5, 7)?,
        parse_num(text, 8, 10)?,
    )
    .map_err(|_| CalendarError::Parse("Graph date is invalid".to_owned()))?;
    let nanos = parse_subsec(text)?;
    let time = Time::new(
        parse_num(text, 11, 13)?,
        parse_num(text, 14, 16)?,
        parse_num(text, 17, 19)?,
        nanos,
    )
    .map_err(|_| CalendarError::Parse("Graph time is invalid".to_owned()))?;
    let datetime = date.at(
        time.hour(),
        time.minute(),
        time.second(),
        time.subsec_nanosecond(),
    );
    if zone.eq_ignore_ascii_case("utc") || zone.is_empty() {
        Ok(TimeZone::UTC
            .to_zoned_datetime(datetime)
            .map_err(|_| CalendarError::Parse("Graph time is out of range".to_owned()))?
            .timestamp())
    } else {
        let tz = TimeZone::get(zone)
            .map_err(|_| CalendarError::Parse("Graph returned an unknown time zone".to_owned()))?;
        Ok(tz
            .to_zoned_datetime(datetime)
            .map_err(|_| CalendarError::Parse("Graph local time is invalid".to_owned()))?
            .timestamp())
    }
}

fn normalize_rfc3339(text: &str) -> String {
    let Some(dot) = text.find('.') else {
        return text.to_owned();
    };
    let mut end = dot + 1;
    let bytes = text.as_bytes();
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end - dot - 1 <= 9 {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    output.push_str(&text[..dot + 1]);
    output.push_str(&text[dot + 1..dot + 10]);
    output.push_str(&text[end..]);
    output
}

fn parse_num(text: &str, start: usize, end: usize) -> Result<i8, CalendarError> {
    text.get(start..end)
        .ok_or_else(|| CalendarError::Parse("Graph datetime is malformed".to_owned()))?
        .parse::<i8>()
        .map_err(|_| CalendarError::Parse("Graph datetime is malformed".to_owned()))
}

fn parse_year(text: &str, start: usize, end: usize) -> Result<i16, CalendarError> {
    text.get(start..end)
        .ok_or_else(|| CalendarError::Parse("Graph datetime is malformed".to_owned()))?
        .parse::<i16>()
        .map_err(|_| CalendarError::Parse("Graph datetime is malformed".to_owned()))
}

fn parse_subsec(text: &str) -> Result<i32, CalendarError> {
    let Some(rest) = text.get(19..) else {
        return Ok(0);
    };
    let Some(fraction) = rest.strip_prefix('.') else {
        return Ok(0);
    };
    let digits: String = fraction
        .chars()
        .take_while(char::is_ascii_digit)
        .take(9)
        .collect();
    if digits.is_empty() {
        return Ok(0);
    }
    let mut padded = digits;
    while padded.len() < 9 {
        padded.push('0');
    }
    padded
        .parse::<i32>()
        .map_err(|_| CalendarError::Parse("Graph fractional seconds are invalid".to_owned()))
}

fn format_timestamp(timestamp: Timestamp) -> String {
    timestamp.to_string()
}

const QUERY_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn encode(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, QUERY_SET).to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use crate::http::HttpResponse;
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

    fn json_response(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn pkce_matches_rfc_vector_and_authorize_url_has_required_fields() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let pkce = Pkce::from_verifier(verifier, "state-123").unwrap();
        assert_eq!(
            pkce.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let config = MicrosoftConfig::new(
            "11111111-2222-3333-4444-555555555555",
            "common",
            "glance://oauth/microsoft",
        )
        .unwrap();
        let url = authorize_url(&config, &pkce, Some("user@example.test"));
        assert!(url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(url.contains("redirect_uri=glance%3A%2F%2Foauth%2Fmicrosoft"));
        assert!(url.contains("login_hint=user%40example.test"));
        assert!(!format!("{pkce:?}").contains(verifier));
    }

    #[test]
    fn redirect_checks_state_and_provider_errors() {
        let code =
            parse_redirect("glance://oauth/microsoft?code=abc%2F123&state=s1", "s1").unwrap();
        assert_eq!(code.code.as_str(), "abc/123");
        assert!(matches!(
            parse_redirect("glance://oauth/microsoft?code=abc&state=wrong", "s1"),
            Err(CalendarError::SignInFailed(_))
        ));
        assert!(matches!(
            parse_redirect(
                "glance://oauth/microsoft?error=access_denied&state=s1",
                "s1"
            ),
            Err(CalendarError::SignInFailed(_))
        ));
    }

    #[test]
    fn exchanges_and_refreshes_tokens_without_leaking_debug() {
        let config = MicrosoftConfig::new(
            "11111111-2222-3333-4444-555555555555",
            "common",
            "glance://oauth/microsoft",
        )
        .unwrap();
        let pkce =
            Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", "state").unwrap();
        let mock = Mock::new(vec![
            json_response(
                200,
                r#"{"access_token":"access-one","refresh_token":"refresh-one","expires_in":3600,"token_type":"Bearer"}"#,
            ),
            json_response(
                400,
                r#"{"error":"invalid_grant","error_description":"expired secret should not leak"}"#,
            ),
        ]);
        let now = "2026-12-16T10:00:00Z".parse::<Timestamp>().unwrap();
        let tokens = exchange_code(&mock, &config, &pkce, "code-one", now).unwrap();
        assert_eq!(tokens.access_token(), "access-one");
        assert_eq!(tokens.refresh_token(), Some("refresh-one"));
        assert_eq!(tokens.expires_at(), now.checked_add(1.hour()).unwrap());
        assert!(!format!("{tokens:?}").contains("access-one"));
        let request = mock.requests.borrow()[0].clone();
        assert_eq!(request.method, "POST");
        assert!(String::from_utf8_lossy(&request.body).contains("code_verifier=dBjft"));
        assert!(String::from_utf8_lossy(&request.body).contains("grant_type=authorization_code"));
        assert!(matches!(
            refresh_tokens(&mock, &config, "refresh-one", now),
            Err(CalendarError::AuthExpired)
        ));
        let vault = tokens.to_vault_json().unwrap();
        let restored = OAuthTokens::from_vault_json(&vault).unwrap();
        assert_eq!(restored.access_token(), "access-one");
        assert_eq!(restored.expires_at(), tokens.expires_at());
    }

    #[test]
    fn parses_graph_calendar_view_and_handles_errors() {
        let mock = Mock::new(vec![json_response(
            200,
            r#"{
              "value": [
                {
                  "id": "occ-1",
                  "iCalUId": "040000008200E00074C5B7101A82E00800000000",
                  "subject": "Design review",
                  "start": {"dateTime": "2026-12-16T10:00:00.0000000", "timeZone": "UTC"},
                  "end": {"dateTime": "2026-12-16T11:00:00.0000000", "timeZone": "UTC"},
                  "isAllDay": false,
                  "location": {"displayName": "Room 1"},
                  "onlineMeetingUrl": "https://teams.microsoft.com/l/meetup-join/123",
                  "isCancelled": false,
                  "responseStatus": {"response": "accepted"}
                },
                {
                  "id": "occ-2",
                  "subject": "Declined",
                  "start": {"dateTime": "2026-12-16T12:00:00.0000000", "timeZone": "UTC"},
                  "end": {"dateTime": "2026-12-16T12:30:00.0000000", "timeZone": "UTC"},
                  "responseStatus": {"response": "declined"}
                }
              ]
            }"#,
        )]);
        let range = TimeRange::new(
            "2026-12-16T00:00:00Z".parse().unwrap(),
            "2026-12-17T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let events = fetch_events(&mock, "access", "work", "cal-1", range).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].uid, "040000008200E00074C5B7101A82E00800000000");
        assert_eq!(events[0].start, "2026-12-16T10:00:00Z".parse().unwrap());
        assert_eq!(
            events[0].meeting_link.as_deref(),
            Some("https://teams.microsoft.com/l/meetup-join/123")
        );
        assert_eq!(events[1].status, EventStatus::Declined);
        let request_url = &mock.requests.borrow()[0].url;
        assert!(request_url.contains("/me/calendars/cal-1/calendarView?"));
        assert!(request_url.contains("startDateTime=2026-12-16T00%3A00%3A00Z"));

        let denied = Mock::new(vec![json_response(
            403,
            r#"{"error":{"code":"ErrorAccessDenied"}}"#,
        )]);
        assert!(matches!(
            fetch_events(&denied, "access", "work", "cal-1", range),
            Err(CalendarError::AccessDenied(_))
        ));
        let expired = Mock::new(vec![json_response(401, "{}")]);
        assert!(matches!(
            fetch_events(&expired, "access", "work", "cal-1", range),
            Err(CalendarError::AuthExpired)
        ));
    }

    #[test]
    fn converts_other_graph_time_zones() {
        let instant =
            parse_graph_datetime("2026-12-16T10:00:00.1234567890", "Asia/Kathmandu").unwrap();
        assert_eq!(
            instant,
            "2026-12-16T04:15:00.123456789Z"
                .parse::<Timestamp>()
                .unwrap()
        );
    }

    fn range() -> TimeRange {
        TimeRange::new(
            "2026-12-16T00:00:00Z".parse().unwrap(),
            "2026-12-17T00:00:00Z".parse().unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn config_and_pkce_validate_their_fields() {
        assert!(MicrosoftConfig::new("", "common", "glance://oauth").is_err());
        assert!(MicrosoftConfig::new("a".repeat(129), "common", "glance://oauth").is_err());
        assert!(MicrosoftConfig::new("id\nx", "common", "glance://oauth").is_err());
        assert!(MicrosoftConfig::new("id", "  ", "glance://oauth").is_err());
        assert!(MicrosoftConfig::new("id", "common", "").is_err());
        assert!(MicrosoftConfig::new("id", "common", "glance://oauth").is_ok());
        assert!(Pkce::from_verifier("short", "state").is_err());
        assert!(Pkce::from_verifier("a".repeat(129), "state").is_err());
        assert!(Pkce::from_verifier("a".repeat(42) + "!", "state").is_err());
        assert!(Pkce::from_verifier("a".repeat(43), "").is_err());
        assert!(Pkce::from_verifier("a".repeat(43), "s\n").is_err());
        let pkce = Pkce::from_verifier("a".repeat(43), "state").unwrap();
        assert!(!format!("{pkce:?}").contains(&"a".repeat(43)));
        let generated = Pkce::generate().unwrap();
        assert_eq!(generated.challenge().len(), 43);
        assert_eq!(generated.state().len(), 22);
    }

    #[test]
    fn redirect_rejects_malformed_urls() {
        assert!(parse_redirect("glance://oauth/microsoft", "s").is_err());
        assert!(parse_redirect("glance://oauth/microsoft?state=s", "s").is_err());
        assert!(parse_redirect("glance://oauth/microsoft?code=&state=s", "s").is_err());
        assert!(parse_redirect("glance://oauth/microsoft?code=abc", "s").is_err());
        assert!(parse_redirect("glance://oauth/microsoft?code=%FF&state=s", "s").is_err());
        let long_code = format!("glance://oauth/microsoft?code={}&state=s", "a".repeat(4097));
        assert!(parse_redirect(&long_code, "s").is_err());
        let huge = format!("glance://oauth/microsoft?{}", "a".repeat(8192));
        assert!(parse_redirect(&huge, "s").is_err());
        let error = parse_redirect(
            "glance://oauth/microsoft?error=access%20denied%3C&state=s",
            "s",
        )
        .unwrap_err();
        assert!(error.to_string().contains("accessdenied"));
    }

    #[test]
    fn fetches_profile_with_mail_or_upn_fallback() {
        let mock = Mock::new(vec![json_response(
            200,
            r#"{"displayName":"Ada","mail":"ada@example.test"}"#,
        )]);
        let profile = fetch_profile(&mock, "token").unwrap();
        assert_eq!(profile.display_name.as_deref(), Some("Ada"));
        assert_eq!(profile.email.as_deref(), Some("ada@example.test"));
        assert_eq!(
            mock.requests.borrow()[0].header_value("Authorization"),
            Some("Bearer token")
        );
        let mock = Mock::new(vec![json_response(
            200,
            r#"{"userPrincipalName":"ada@example.test"}"#,
        )]);
        let profile = fetch_profile(&mock, "token").unwrap();
        assert_eq!(profile.display_name, None);
        assert_eq!(profile.email.as_deref(), Some("ada@example.test"));
        let mock = Mock::new(vec![json_response(401, "{}")]);
        assert!(matches!(
            fetch_profile(&mock, "token"),
            Err(CalendarError::AuthExpired)
        ));
        let mock = Mock::new(vec![json_response(200, "not json")]);
        assert!(matches!(
            fetch_profile(&mock, "token"),
            Err(CalendarError::Parse(_))
        ));
    }

    #[test]
    fn lists_calendars_and_skips_invalid_items() {
        let body = r##"{"value":[
            {"id":"cal-1","name":"Work","hexColor":"#AABBCC"},
            {"id":"cal-2","hexColor":"#12345"},
            {"id":"","name":"Empty"},
            {"id":"cal-3","name":"Long","hexColor":"#1234567"},
            {"name":"No id"}
        ]}"##;
        let mock = Mock::new(vec![json_response(200, body)]);
        let calendars = list_calendars(&mock, "token").unwrap();
        assert_eq!(calendars.len(), 3);
        assert_eq!(calendars[0].name, "Work");
        assert_eq!(calendars[0].color.as_deref(), Some("#AABBCC"));
        assert_eq!(calendars[1].name, "Calendar");
        assert_eq!(calendars[1].color, None);
        let mock = Mock::new(vec![json_response(200, r#"{"value":[]}"#)]);
        assert!(list_calendars(&mock, "token").unwrap().is_empty());
        let mock = Mock::new(vec![json_response(200, r#"{}"#)]);
        assert!(matches!(
            list_calendars(&mock, "token"),
            Err(CalendarError::Parse(_))
        ));
        let items: Vec<String> = (0..513)
            .map(|index| format!(r#"{{"id":"cal-{index}"}}"#))
            .collect();
        let body = format!(r#"{{"value":[{}]}}"#, items.join(","));
        let mock = Mock::new(vec![json_response(200, &body)]);
        assert!(matches!(
            list_calendars(&mock, "token"),
            Err(CalendarError::TooLarge)
        ));
    }

    #[test]
    fn follows_graph_pagination_and_rejects_foreign_next_links() {
        let page_one = r#"{"value":[{"id":"e1","start":{"dateTime":"2026-12-16T10:00:00Z"},"end":{"dateTime":"2026-12-16T11:00:00Z"}}],"@odata.nextLink":"https://graph.microsoft.com/v1.0/me/calendars/cal-1/calendarView?$skiptoken=abc"}"#;
        let page_two = r#"{"value":[{"id":"e2","start":{"dateTime":"2026-12-16T12:00:00Z"},"end":{"dateTime":"2026-12-16T13:00:00Z"}}]}"#;
        let mock = Mock::new(vec![
            json_response(200, page_one),
            json_response(200, page_two),
        ]);
        let events = fetch_events(&mock, "token", "a", "cal-1", range()).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            mock.requests.borrow()[1].url,
            "https://graph.microsoft.com/v1.0/me/calendars/cal-1/calendarView?$skiptoken=abc"
        );
        let mock = Mock::new(vec![json_response(
            200,
            r#"{"value":[],"@odata.nextLink":"https://evil.test/x"}"#,
        )]);
        assert!(matches!(
            fetch_events(&mock, "token", "a", "cal-1", range()),
            Err(CalendarError::Api(_))
        ));
        let page = r#"{"value":[],"@odata.nextLink":"https://graph.microsoft.com/v1.0/next"}"#;
        let mock = Mock::new((0..50).map(|_| json_response(200, page)).collect());
        assert!(matches!(
            fetch_events(&mock, "token", "a", "cal-1", range()),
            Err(CalendarError::TooLarge)
        ));
    }

    #[test]
    fn graph_event_parsing_handles_missing_and_bad_fields() {
        let event = |json: &str| {
            let body = format!(r#"{{"value":[{json}]}}"#);
            let mock = Mock::new(vec![json_response(200, &body)]);
            fetch_events(&mock, "token", "a", "cal-1", range())
        };
        // Items without an id are skipped.
        assert!(
            event(r#"{"start":{"dateTime":"2026-12-16T10:00:00Z"},"end":{"dateTime":"2026-12-16T11:00:00Z"}}"#)
                .unwrap()
                .is_empty()
        );
        // Missing start or end is an error.
        assert!(matches!(
            event(r#"{"id":"x"}"#),
            Err(CalendarError::Parse(_))
        ));
        assert!(matches!(
            event(r#"{"id":"x","start":{"dateTime":"2026-12-16T10:00:00Z"}}"#),
            Err(CalendarError::Parse(_))
        ));
        // An event ending before it starts is an error.
        assert!(matches!(
            event(
                r#"{"id":"x","start":{"dateTime":"2026-12-16T11:00:00Z"},"end":{"dateTime":"2026-12-16T10:00:00Z"}}"#
            ),
            Err(CalendarError::Parse(_))
        ));
        // Defaults: no subject, cancelled status and all-day flag.
        let events = event(
            r#"{"id":"x","isCancelled":true,"isAllDay":true,"start":{"dateTime":"2026-12-16T10:00:00Z"},"end":{"dateTime":"2026-12-16T11:00:00Z"}}"#,
        )
        .unwrap();
        assert_eq!(events[0].title, "(No title)");
        assert_eq!(events[0].status, EventStatus::Cancelled);
        assert!(events[0].all_day);
        assert_eq!(events[0].uid, "x");
        // Tentative status and blank iCalUId fall back to the id.
        let events = event(
            r#"{"id":"x","iCalUId":"  ","responseStatus":{"response":"tentativelyAccepted"},"start":{"dateTime":"2026-12-16T10:00:00Z"},"end":{"dateTime":"2026-12-16T11:00:00Z"}}"#,
        )
        .unwrap();
        assert_eq!(events[0].status, EventStatus::Tentative);
        assert_eq!(events[0].uid, "x");
        // A non-http online meeting URL falls back to text extraction.
        let events = event(
            r#"{"id":"x","onlineMeetingUrl":"ftp://bad","bodyPreview":"join https://zoom.us/j/1","start":{"dateTime":"2026-12-16T10:00:00Z"},"end":{"dateTime":"2026-12-16T11:00:00Z"}}"#,
        )
        .unwrap();
        assert_eq!(
            events[0].meeting_link.as_deref(),
            Some("https://zoom.us/j/1")
        );
        // Events outside the range are dropped, and oversized ids are skipped.
        assert!(
            event(r#"{"id":"x","start":{"dateTime":"2026-12-20T10:00:00Z"},"end":{"dateTime":"2026-12-20T11:00:00Z"}}"#)
                .unwrap()
                .is_empty()
        );
        let long_id = "x".repeat(513);
        assert!(
            event(&format!(
                r#"{{"id":"{long_id}","start":{{"dateTime":"2026-12-16T10:00:00Z"}},"end":{{"dateTime":"2026-12-16T11:00:00Z"}}}}"#
            ))
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn parses_graph_datetime_formats() {
        assert_eq!(
            parse_graph_datetime("2026-12-16T10:00:00Z", "UTC").unwrap(),
            "2026-12-16T10:00:00Z".parse().unwrap()
        );
        assert_eq!(
            parse_graph_datetime("2026-12-16T10:00:00", "UTC").unwrap(),
            "2026-12-16T10:00:00Z".parse().unwrap()
        );
        assert_eq!(
            parse_graph_datetime("2026-12-16T10:00:00", "").unwrap(),
            "2026-12-16T10:00:00Z".parse().unwrap()
        );
        assert_eq!(
            parse_graph_datetime("2026-12-16T10:00:00.1234567890123", "UTC").unwrap(),
            "2026-12-16T10:00:00.123456789Z".parse().unwrap()
        );
        assert_eq!(
            parse_graph_datetime("2026-12-16T10:00:00.5", "UTC").unwrap(),
            "2026-12-16T10:00:00.5Z".parse().unwrap()
        );
        assert!(parse_graph_datetime("not a date", "UTC").is_err());
        assert!(parse_graph_datetime("2026-13-16T10:00:00", "UTC").is_err());
        assert!(parse_graph_datetime("2026-12-16T25:00:00", "UTC").is_err());
        assert!(parse_graph_datetime("2026-12-16T10:00:00", "Not/AZone").is_err());
        assert!(parse_graph_datetime(&"1".repeat(65), "UTC").is_err());
        assert!(parse_graph_datetime("2026-12-16 10:00:00", "UTC").is_err());
    }

    #[test]
    fn graph_status_errors_map_to_calendar_errors() {
        let profile = |status: u16| {
            let mock = Mock::new(vec![json_response(status, r#"{"error":"boom"}"#)]);
            fetch_profile(&mock, "token")
        };
        assert!(matches!(profile(404), Err(CalendarError::Api(_))));
        assert!(matches!(profile(410), Err(CalendarError::AuthExpired)));
        assert!(matches!(profile(429), Err(CalendarError::Api(_))));
        assert!(matches!(profile(500), Err(CalendarError::Api(_))));
    }

    #[test]
    fn token_errors_map_by_status() {
        let config = MicrosoftConfig::new("id", "common", "glance://oauth").unwrap();
        let pkce = Pkce::from_verifier("a".repeat(43), "state").unwrap();
        let now = "2026-12-16T10:00:00Z".parse::<Timestamp>().unwrap();
        let mock = Mock::new(vec![json_response(403, r#"{"error":"access_denied"}"#)]);
        assert!(matches!(
            exchange_code(&mock, &config, &pkce, "code", now),
            Err(CalendarError::AccessDenied(_))
        ));
        let mock = Mock::new(vec![json_response(429, "{}")]);
        assert!(matches!(
            exchange_code(&mock, &config, &pkce, "code", now),
            Err(CalendarError::Api(_))
        ));
        let mock = Mock::new(vec![json_response(500, r#"{"error":"server<error>"}"#)]);
        assert!(matches!(
            exchange_code(&mock, &config, &pkce, "code", now),
            Err(CalendarError::Api(_))
        ));
        let mock = Mock::new(vec![json_response(200, "not json")]);
        assert!(matches!(
            exchange_code(&mock, &config, &pkce, "code", now),
            Err(CalendarError::Parse(_))
        ));
        let mock = Mock::new(vec![json_response(200, r#"{"refresh_token":"r"}"#)]);
        assert!(matches!(
            exchange_code(&mock, &config, &pkce, "code", now),
            Err(CalendarError::Parse(_))
        ));
        let mock = Mock::new(vec![json_response(400, r#"{"error":"invalid_grant"}"#)]);
        assert!(matches!(
            refresh_tokens(&mock, &config, "refresh", now),
            Err(CalendarError::AuthExpired)
        ));
        assert!(matches!(
            refresh_tokens(&mock, &config, "", now),
            Err(CalendarError::AuthExpired)
        ));
        assert!(matches!(
            refresh_tokens(&mock, &config, &"a".repeat(8193), now),
            Err(CalendarError::AuthExpired)
        ));
    }

    #[test]
    fn token_expiry_is_clamped() {
        let config = MicrosoftConfig::new("id", "common", "glance://oauth").unwrap();
        let pkce = Pkce::from_verifier("a".repeat(43), "state").unwrap();
        let now = "2026-12-16T10:00:00Z".parse::<Timestamp>().unwrap();
        let mock = Mock::new(vec![json_response(
            200,
            r#"{"access_token":"a","expires_in":1}"#,
        )]);
        let tokens = exchange_code(&mock, &config, &pkce, "code", now).unwrap();
        assert_eq!(tokens.expires_at(), now.checked_add(60.seconds()).unwrap());
        let mock = Mock::new(vec![json_response(
            200,
            r#"{"access_token":"a","expires_in":999999999}"#,
        )]);
        let tokens = exchange_code(&mock, &config, &pkce, "code", now).unwrap();
        assert_eq!(
            tokens.expires_at(),
            now.checked_add((7 * 86_400).seconds()).unwrap()
        );
        let mock = Mock::new(vec![json_response(200, r#"{"access_token":"a"}"#)]);
        let tokens = exchange_code(&mock, &config, &pkce, "code", now).unwrap();
        assert_eq!(
            tokens.expires_at(),
            now.checked_add(3600.seconds()).unwrap()
        );
        assert!(!tokens.is_expired(now));
        assert!(tokens.is_expired(tokens.expires_at()));
    }

    #[test]
    fn vault_json_round_trip_rejects_bad_payloads() {
        let tokens = OAuthTokens {
            access_token: SecretString::new("a"),
            refresh_token: None,
            expires_at: "2026-12-16T10:00:00Z".parse().unwrap(),
        };
        let json = tokens.to_vault_json().unwrap();
        let restored = OAuthTokens::from_vault_json(&json).unwrap();
        assert_eq!(restored.refresh_token(), None);
        assert!(OAuthTokens::from_vault_json("not json").is_err());
        assert!(OAuthTokens::from_vault_json(&"a".repeat(32 * 1024 + 1)).is_err());
        assert!(
            OAuthTokens::from_vault_json(
                r#"{"access_token":"a","refresh_token":null,"expires_at":"bad"}"#
            )
            .is_err()
        );
    }
}
