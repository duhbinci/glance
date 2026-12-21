//! Local control channel used by pair, devices, revoke and status.
//!
//! The helper listens on a random port on 127.0.0.1 and writes the port and a random token to
//! `control.json` in the data folder (which sits under the user's own `%LOCALAPPDATA%`). Every
//! request must carry that token.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use glance_helper_core::{HelperHandle, PairingOutcome};
use glance_protocol::{Ident, Permissions};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};

const MAX_REQUEST_BYTES: usize = 4096;
const IO_LIMIT: Duration = Duration::from_secs(5);
const MAX_CLIENTS: usize = 4;

/// State shared with control request handlers.
pub struct RunState {
    /// Running helper handle.
    pub helper: Arc<HelperHandle>,
    /// Addresses put in pairing offers.
    pub advertise: Vec<String>,
    /// Token every request must carry.
    pub token: String,
}

/// Where a running helper's control channel can be reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlInfo {
    /// Port on 127.0.0.1.
    pub port: u16,
    /// Request token.
    pub token: String,
}

/// Returns the control info file path inside the data folder.
pub fn control_path(data_dir: &Path) -> PathBuf {
    data_dir.join("control.json")
}

/// Makes a new random 32-byte token as hex.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "could not make a control token".to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Writes the control info file.
pub fn write_control_info(data_dir: &Path, info: &ControlInfo) -> Result<(), String> {
    let text = json!({"port": info.port, "token": info.token}).to_string();
    std::fs::write(control_path(data_dir), text)
        .map_err(|_| "could not write the control file".to_string())
}

/// Reads the control info file.
#[allow(dead_code)] // the CLI client is gone; the tray runs the runtime in process
pub fn read_control_info(data_dir: &Path) -> Result<ControlInfo, String> {
    let missing = || "no helper is running for this data folder".to_string();
    let text = std::fs::read_to_string(control_path(data_dir)).map_err(|_| missing())?;
    parse_control_info(&text).ok_or_else(missing)
}

/// Parses control info file text.
#[allow(dead_code)] // see read_control_info
pub fn parse_control_info(text: &str) -> Option<ControlInfo> {
    let value: Value = serde_json::from_str(text).ok()?;
    let port = u16::try_from(value.get("port")?.as_u64()?).ok()?;
    let token = value.get("token")?.as_str()?.to_string();
    if port == 0 || token.is_empty() {
        return None;
    }
    Some(ControlInfo { port, token })
}

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
enum ControlRequest {
    Pair {
        #[serde(default)]
        permissions: Permissions,
        #[serde(default)]
        provision: bool,
    },
    Devices,
    Revoke {
        id: Ident,
    },
    Status,
}

/// Checks the token in a request line and returns the request without it.
fn authorize(line: &str, token: &str) -> Result<ControlRequest, &'static str> {
    let mut value: Value = serde_json::from_str(line).map_err(|_| "invalid request")?;
    let object = value.as_object_mut().ok_or("invalid request")?;
    let given = object.remove("token");
    let given = given.as_ref().and_then(Value::as_str).unwrap_or("");
    if !constant_time_eq(given.as_bytes(), token.as_bytes()) {
        return Err("bad control token");
    }
    serde_json::from_value(value).map_err(|_| "invalid request")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Serves control clients until shutdown.
pub async fn serve_control(
    listener: TcpListener,
    state: Arc<RunState>,
    mut shutdown: watch::Receiver<bool>,
) {
    let semaphore = Arc::new(Semaphore::new(MAX_CLIENTS));
    let mut clients = tokio::task::JoinSet::new();
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, peer)) => {
                        if !peer.ip().is_loopback() {
                            drop(stream);
                            continue;
                        }
                        if let Ok(permit) = Arc::clone(&semaphore).try_acquire_owned() {
                            let task_state = Arc::clone(&state);
                            clients.spawn(async move {
                                let _permit = permit;
                                let _ = handle_client(stream, task_state).await;
                            });
                        }
                    }
                    Err(_) => {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                            _ = shutdown.changed() => break,
                        }
                    }
                }
            }
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
        }
    }
    clients.abort_all();
    while clients.join_next().await.is_some() {}
}

async fn handle_client(mut stream: TcpStream, state: Arc<RunState>) -> Result<(), ()> {
    let line = match read_request_line(&mut stream).await {
        Ok(Some(line)) => line,
        Ok(None) => return Ok(()),
        Err(ControlReadError::TooLarge) => {
            send_error(&mut stream, "request is too large").await;
            return Ok(());
        }
        Err(ControlReadError::Io) => return Err(()),
    };
    let request = match authorize(&line, &state.token) {
        Ok(request) => request,
        Err(message) => {
            send_error(&mut stream, message).await;
            return Ok(());
        }
    };

    match request {
        ControlRequest::Pair {
            permissions,
            provision,
        } => handle_pair(stream, state, permissions, provision).await,
        ControlRequest::Devices => match state.helper.devices() {
            Ok(devices) => {
                let list: Vec<Value> = devices
                    .into_iter()
                    .map(|phone| {
                        json!({
                            "id": phone.id,
                            "name": phone.name,
                            "permissions": phone.permissions,
                            "provision": phone.provision,
                            "pairedAt": phone.paired_at,
                            "lastSeen": phone.last_seen,
                        })
                    })
                    .collect();
                let response = json!({"ok": true, "devices": list}).to_string();
                let _ = write_line(&mut stream, &response).await;
            }
            Err(_) => send_error(&mut stream, "could not read devices").await,
        },
        ControlRequest::Revoke { id } => match state.helper.revoke(&id).await {
            Ok(true) => {
                let _ = write_line(&mut stream, &json!({"ok": true, "id": id}).to_string()).await;
            }
            Ok(false) => send_error(&mut stream, "unknown device id").await,
            Err(_) => send_error(&mut stream, "could not revoke device").await,
        },
        ControlRequest::Status => {
            let status = state.helper.status();
            let modules: Vec<Value> = status
                .modules
                .into_iter()
                .map(|module| {
                    let topics: Vec<Value> = module
                        .topics
                        .into_iter()
                        .map(|topic| {
                            let age = topic
                                .last_age
                                .map(|age| u64::try_from(age.as_millis()).unwrap_or(u64::MAX));
                            json!({"topic": topic.topic, "ageMs": age})
                        })
                        .collect();
                    json!({"id": module.id, "topics": topics})
                })
                .collect();
            let uptime_ms = u64::try_from(status.uptime.as_millis()).unwrap_or(u64::MAX);
            let response = json!({
                "ok": true,
                "id": status.id,
                "name": status.name,
                "version": status.version,
                "uptimeMs": uptime_ms,
                "connectedPhones": status.connected_phones,
                "modules": modules,
            })
            .to_string();
            let _ = write_line(&mut stream, &response).await;
        }
    }
    Ok(())
}

async fn handle_pair(
    mut stream: TcpStream,
    state: Arc<RunState>,
    permissions: Permissions,
    provision: bool,
) {
    let mut handle =
        match state
            .helper
            .open_pairing_with(permissions, provision, state.advertise.clone())
        {
            Ok(handle) => handle,
            Err(error) => {
                send_error(&mut stream, &error.to_string()).await;
                return;
            }
        };
    let Ok(uri) = handle.offer().to_uri() else {
        send_error(&mut stream, "could not build pairing offer").await;
        return;
    };
    let remaining_ms = u64::try_from(handle.remaining().as_millis()).unwrap_or(u64::MAX);
    let first = json!({"ok": true, "uri": uri, "remainingMs": remaining_ms}).to_string();
    if write_line(&mut stream, &first).await.is_err() {
        handle.cancel();
        return;
    }

    let mut byte = [0u8; 1];
    let outcome = tokio::select! {
        outcome = handle.wait() => Some(outcome),
        _ = stream.read(&mut byte) => None,
    };
    let Some(outcome) = outcome else {
        handle.cancel();
        return;
    };
    let response = match outcome {
        PairingOutcome::Paired {
            name,
            permissions,
            provision,
        } => json!({
            "ok": true,
            "status": "paired",
            "name": name,
            "permissions": permissions,
            "provision": provision,
        }),
        PairingOutcome::Expired => json!({"ok": true, "status": "expired"}),
        PairingOutcome::Replaced => json!({"ok": true, "status": "replaced"}),
        PairingOutcome::Cancelled => json!({"ok": true, "status": "cancelled"}),
        PairingOutcome::Pending => json!({"ok": true, "status": "pending"}),
    }
    .to_string();
    let _ = write_line(&mut stream, &response).await;
}

async fn send_error(stream: &mut TcpStream, message: &str) {
    let response = json!({"ok": false, "error": message}).to_string();
    let _ = write_line(stream, &response).await;
}

async fn write_line(stream: &mut TcpStream, text: &str) -> Result<(), ()> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(b'\n');
    match tokio::time::timeout(IO_LIMIT, stream.write_all(&bytes)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(()),
    }
}

enum ControlReadError {
    TooLarge,
    Io,
}

async fn read_request_line(stream: &mut TcpStream) -> Result<Option<String>, ControlReadError> {
    let deadline = tokio::time::Instant::now() + IO_LIMIT;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        let read = match tokio::time::timeout_at(deadline, stream.read(&mut chunk)).await {
            Ok(Ok(read)) => read,
            _ => return Err(ControlReadError::Io),
        };
        if read == 0 {
            if buffer.is_empty() {
                return Ok(None);
            }
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.contains(&b'\n') {
            break;
        }
        if buffer.len() > MAX_REQUEST_BYTES {
            return Err(ControlReadError::TooLarge);
        }
    }
    if buffer.len() > MAX_REQUEST_BYTES {
        return Err(ControlReadError::TooLarge);
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == b'\n')
        .unwrap_or(buffer.len());
    let mut line = &buffer[..end];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    String::from_utf8(line.to_vec())
        .map(Some)
        .map_err(|_| ControlReadError::Io)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_helper_core::{Helper, HelperConfig};
    use std::net::{Ipv4Addr, SocketAddr};
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[test]
    fn token_is_checked_and_removed() {
        assert!(matches!(
            authorize(r#"{"cmd":"status","token":"abc"}"#, "abc"),
            Ok(ControlRequest::Status)
        ));
        assert_eq!(
            authorize(r#"{"cmd":"status","token":"abd"}"#, "abc").err(),
            Some("bad control token")
        );
        assert_eq!(
            authorize(r#"{"cmd":"status"}"#, "abc").err(),
            Some("bad control token")
        );
        assert_eq!(
            authorize(r#"{"cmd":"nope","token":"abc"}"#, "abc").err(),
            Some("invalid request")
        );
        // A non-string token never matches.
        assert_eq!(
            authorize(r#"{"cmd":"status","token":5}"#, "abc").err(),
            Some("bad control token")
        );
        // Not JSON, or JSON that is not an object.
        assert_eq!(authorize("not json", "abc").err(), Some("invalid request"));
        assert_eq!(authorize("[1]", "abc").err(), Some("invalid request"));
        // Unknown fields next to the tag are ignored (internally tagged enums).
        assert!(matches!(
            authorize(r#"{"cmd":"status","token":"abc","x":1}"#, "abc"),
            Ok(ControlRequest::Status)
        ));
        // A command missing a required field is invalid, not unauthorized.
        assert_eq!(
            authorize(r#"{"cmd":"revoke","token":"abc"}"#, "abc").err(),
            Some("invalid request")
        );
        assert!(matches!(
            authorize(r#"{"cmd":"devices","token":"abc"}"#, "abc"),
            Ok(ControlRequest::Devices)
        ));
        assert!(matches!(
            authorize(r#"{"cmd":"revoke","token":"abc","id":"phone1"}"#, "abc"),
            Ok(ControlRequest::Revoke { .. })
        ));
        match authorize(r#"{"cmd":"pair","token":"abc"}"#, "abc") {
            Ok(ControlRequest::Pair {
                permissions,
                provision,
            }) => {
                assert_eq!(permissions, Permissions::default());
                assert!(!provision);
            }
            _ => panic!("pair request was not parsed"),
        }
        assert!(matches!(
            authorize(
                r#"{"cmd":"pair","token":"abc","permissions":{"view":true,"media":true,"actions":true},"provision":true}"#,
                "abc"
            ),
            Ok(ControlRequest::Pair {
                provision: true,
                ..
            })
        ));
    }

    #[test]
    fn tokens_compare_in_constant_time() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"a"));
    }

    #[test]
    fn tokens_are_hex_and_unique() {
        let a = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, new_token().unwrap());
    }

    #[test]
    fn control_info_parses() {
        let info = parse_control_info(r#"{"port":5000,"token":"t"}"#).unwrap();
        assert_eq!(info.port, 5000);
        assert_eq!(info.token, "t");
        assert!(parse_control_info(r#"{"port":0,"token":"t"}"#).is_none());
        assert!(parse_control_info("junk").is_none());
        // Out of u16 range, missing or wrongly typed fields.
        assert!(parse_control_info(r#"{"port":70000,"token":"t"}"#).is_none());
        assert!(parse_control_info(r#"{"port":5000}"#).is_none());
        assert!(parse_control_info(r#"{"port":5000,"token":""}"#).is_none());
        assert!(parse_control_info(r#"{"port":5000,"token":1}"#).is_none());
        assert!(parse_control_info(r#"{"port":"5000","token":"t"}"#).is_none());
        assert!(parse_control_info("[]").is_none());
        // Extra fields are ignored.
        assert_eq!(
            parse_control_info(r#"{"port":1,"token":"t","extra":true}"#),
            Some(ControlInfo {
                port: 1,
                token: "t".to_string(),
            })
        );
    }

    #[test]
    fn control_info_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("glance-control-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = || "no helper is running for this data folder".to_string();
        assert_eq!(read_control_info(&dir).unwrap_err(), missing());
        let info = ControlInfo {
            port: 4321,
            token: "tok".to_string(),
        };
        write_control_info(&dir, &info).unwrap();
        assert_eq!(read_control_info(&dir).unwrap(), info);
        // Unreadable or unparsable files are reported as "not running".
        std::fs::write(control_path(&dir), "junk").unwrap();
        assert_eq!(read_control_info(&dir).unwrap_err(), missing());
        // Writing into a missing folder fails with a short message.
        assert_eq!(
            write_control_info(&dir.join("missing"), &info).unwrap_err(),
            "could not write the control file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn request_lines_are_trimmed_and_bounded() {
        async fn read_all(input: &[u8]) -> Result<Option<String>, ControlReadError> {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let input = input.to_vec();
            let client = tokio::spawn(async move {
                let mut stream = TcpStream::connect(addr).await.unwrap();
                let _ = stream.write_all(&input).await;
                let _ = stream.shutdown().await;
            });
            let (mut server, _) = listener.accept().await.unwrap();
            let result = read_request_line(&mut server).await;
            client.await.unwrap();
            result
        }

        assert_eq!(
            read_all(b"hello\nworld").await.ok().flatten(),
            Some("hello".to_string())
        );
        // CRLF is accepted and stripped.
        assert_eq!(
            read_all(b"hello\r\n").await.ok().flatten(),
            Some("hello".to_string())
        );
        // A last line without a newline ends at EOF.
        assert_eq!(
            read_all(b"tail").await.ok().flatten(),
            Some("tail".to_string())
        );
        // An empty connection is not a request.
        assert_eq!(read_all(b"").await.ok().flatten(), None);
        let too_long = vec![b'a'; MAX_REQUEST_BYTES + 2];
        assert!(read_all(&too_long).await.is_err());
        // Invalid UTF-8 is an I/O error, not a request.
        assert!(read_all(&[0xff, b'\n']).await.is_err());
    }

    #[tokio::test]
    async fn responses_are_newline_terminated_json() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            write_line(&mut stream, "plain").await.unwrap();
            send_error(&mut stream, "nope").await;
        });
        let mut client = TcpStream::connect(addr).await.unwrap();
        let mut text = String::new();
        client.read_to_string(&mut text).await.unwrap();
        server.await.unwrap();
        assert_eq!(text, "plain\n{\"error\":\"nope\",\"ok\":false}\n");
    }

    /// A running helper and the state the control handlers read.
    async fn test_state(tag: &str) -> (Arc<RunState>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("glance-control-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = Helper::start(
            HelperConfig::new(
                dir.clone(),
                "Test PC",
                vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
            ),
            Vec::new(),
        )
        .await
        .unwrap();
        let state = Arc::new(RunState {
            helper: Arc::new(helper),
            advertise: vec!["127.0.0.1:1".to_string()],
            token: "tok".to_string(),
        });
        (state, dir)
    }

    /// Sends one request line to `handle_client` and returns the whole answer.
    async fn request(state: &Arc<RunState>, line: &str) -> String {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_state = Arc::clone(state);
        let line = format!("{line}\n");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_client(stream, server_state).await.unwrap();
        });
        let mut client = TcpStream::connect(addr).await.unwrap();
        client.write_all(line.as_bytes()).await.unwrap();
        let mut text = String::new();
        client.read_to_string(&mut text).await.unwrap();
        server.await.unwrap();
        text
    }

    #[tokio::test]
    async fn client_requests_get_answers() {
        let (state, dir) = test_state("answers").await;

        let text = request(&state, r#"{"cmd":"status","token":"tok"}"#).await;
        let value: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["name"], "Test PC");
        assert_eq!(value["connectedPhones"], 0);
        assert!(value["modules"].is_array());
        assert!(value["uptimeMs"].as_u64().is_some());

        let text = request(&state, r#"{"cmd":"devices","token":"tok"}"#).await;
        let value: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["devices"], json!([]));

        let text = request(&state, r#"{"cmd":"revoke","token":"tok","id":"nobody"}"#).await;
        assert!(text.contains("unknown device id"), "{text}");

        let text = request(&state, r#"{"cmd":"status","token":"bad"}"#).await;
        assert!(text.contains("bad control token"), "{text}");

        let text = request(&state, "junk").await;
        assert!(text.contains("invalid request"), "{text}");

        let text = request(&state, &"x".repeat(MAX_REQUEST_BYTES + 2)).await;
        assert!(text.contains("request is too large"), "{text}");

        state.helper.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pair_request_opens_a_code_and_hangup_cancels_it() {
        let (state, dir) = test_state("pair").await;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_state = Arc::clone(&state);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_client(stream, server_state).await.unwrap();
        });
        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(
                b"{\"cmd\":\"pair\",\"token\":\"tok\",\"permissions\":{\"view\":true,\"media\":true,\"actions\":false},\"provision\":true}\n",
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["ok"], true);
        assert!(value["uri"].as_str().unwrap().starts_with("glance:"));
        assert!(value["remainingMs"].as_u64().unwrap() > 0);
        // Hanging up cancels the open code and ends the handler.
        drop(reader);
        server.await.unwrap();
        state.helper.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn serve_control_answers_then_stops() {
        let (state, dir) = test_state("serve").await;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(serve_control(listener, Arc::clone(&state), shutdown_rx));
        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(b"{\"cmd\":\"status\",\"token\":\"tok\"}\n")
            .await
            .unwrap();
        let mut reader = BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["name"], "Test PC");
        drop(reader);
        shutdown.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
        state.helper.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
