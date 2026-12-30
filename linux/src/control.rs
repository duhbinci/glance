//! Local Unix control socket used by the commands (pair, devices, revoke, status) and the window.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use glance_helper_core::{HelperHandle, PairingOutcome};
use glance_protocol::{Ident, Permissions};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, Semaphore, watch};

const MAX_REQUEST_BYTES: usize = 4096;
const IO_LIMIT: Duration = Duration::from_secs(5);
const MAX_CLIENTS: usize = 4;

/// State shared with control socket request handlers.
pub struct RunState {
    /// Running helper handle.
    pub helper: Arc<HelperHandle>,
    /// Advertise addresses for pairing offers.
    pub advertise: Vec<String>,
    /// The settings file, checked before a restart.
    pub config: PathBuf,
    /// Told to start again with the settings as they are now.
    pub restart: Notify,
}

/// Returns the control socket path inside the data folder.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("control.sock")
}

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
enum ControlRequest {
    Pair {
        #[serde(default)]
        permissions: Permissions,
    },
    Devices,
    Revoke {
        id: Ident,
    },
    Status,
    Log,
    Restart,
}

/// Serves control socket clients until shutdown.
pub async fn serve_control(
    listener: UnixListener,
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
                    Ok((stream, _)) => {
                        match Arc::clone(&semaphore).try_acquire_owned() {
                            Ok(permit) => {
                                let task_state = Arc::clone(&state);
                                clients.spawn(async move {
                                    let _permit = permit;
                                    let _ = handle_client(stream, task_state).await;
                                });
                            }
                            Err(_) => {
                                drop(stream);
                            }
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

async fn handle_client(mut stream: UnixStream, state: Arc<RunState>) -> Result<(), ()> {
    let line = match read_request_line(&mut stream).await {
        Ok(Some(line)) => line,
        Ok(None) => return Ok(()),
        Err(ControlReadError::TooLarge) => {
            let response = json!({"ok": false, "error": "request is too large"}).to_string();
            let _ = write_line(&mut stream, &response).await;
            return Ok(());
        }
        Err(ControlReadError::Io) => return Err(()),
    };
    let request: ControlRequest = match serde_json::from_str(&line) {
        Ok(request) => request,
        Err(_) => {
            let response = json!({"ok": false, "error": "invalid request"}).to_string();
            let _ = write_line(&mut stream, &response).await;
            return Ok(());
        }
    };

    match request {
        ControlRequest::Pair { permissions } => {
            handle_pair(stream, state, permissions).await;
        }
        ControlRequest::Devices => match state.helper.devices() {
            Ok(devices) => {
                let list: Vec<serde_json::Value> = devices
                    .into_iter()
                    .map(|phone| {
                        json!({
                            "id": phone.id,
                            "name": phone.name,
                            "connected": state.helper.is_connected(&phone.id),
                            "permissions": phone.permissions,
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
                let response = json!({"ok": true, "id": id}).to_string();
                let _ = write_line(&mut stream, &response).await;
            }
            Ok(false) => send_error(&mut stream, "unknown device id").await,
            Err(_) => send_error(&mut stream, "could not revoke device").await,
        },
        ControlRequest::Log => {
            let response = json!({"ok": true, "lines": crate::logs::recent()}).to_string();
            let _ = write_line(&mut stream, &response).await;
        }
        ControlRequest::Restart => match crate::config::load_config(&state.config) {
            Ok(_) => {
                let response = json!({"ok": true}).to_string();
                let _ = write_line(&mut stream, &response).await;
                state.restart.notify_one();
            }
            Err(error) => send_error(&mut stream, &error).await,
        },
        ControlRequest::Status => {
            let status = state.helper.status();
            let modules: Vec<serde_json::Value> = status
                .modules
                .into_iter()
                .map(|module| {
                    let topics: Vec<serde_json::Value> = module
                        .topics
                        .into_iter()
                        .map(|topic| {
                            json!({
                                "topic": topic.topic,
                                "ageMs": topic.last_age.map(|age| u64::try_from(age.as_millis()).unwrap_or(u64::MAX)),
                            })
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

async fn handle_pair(mut stream: UnixStream, state: Arc<RunState>, permissions: Permissions) {
    if state.advertise.is_empty() {
        send_error(
            &mut stream,
            "no advertise address; set advertise in the config",
        )
        .await;
        return;
    }
    let mut handle = match state
        .helper
        .open_pairing(permissions, state.advertise.clone())
    {
        Ok(handle) => handle,
        Err(error) => {
            send_error(&mut stream, &error.to_string()).await;
            return;
        }
    };
    let uri = match handle.offer().to_uri() {
        Ok(uri) => uri,
        Err(_) => {
            send_error(&mut stream, "could not build pairing offer").await;
            return;
        }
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
            name, permissions, ..
        } => json!({
            "ok": true,
            "status": "paired",
            "name": name,
            "permissions": permissions,
        }),
        PairingOutcome::Expired => json!({"ok": true, "status": "expired"}),
        PairingOutcome::Replaced => json!({"ok": true, "status": "replaced"}),
        PairingOutcome::Cancelled => json!({"ok": true, "status": "cancelled"}),
        PairingOutcome::Pending => json!({"ok": true, "status": "pending"}),
    }
    .to_string();
    let _ = write_line(&mut stream, &response).await;
}

async fn send_error(stream: &mut UnixStream, message: &str) {
    let response = json!({"ok": false, "error": message}).to_string();
    let _ = write_line(stream, &response).await;
}

async fn write_line(stream: &mut UnixStream, text: &str) -> Result<(), ()> {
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

async fn read_request_line(stream: &mut UnixStream) -> Result<Option<String>, ControlReadError> {
    let deadline = tokio::time::Instant::now() + IO_LIMIT;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        let read = match tokio::time::timeout_at(deadline, stream.read(&mut chunk)).await {
            Ok(Ok(read)) => read,
            Ok(Err(_)) => return Err(ControlReadError::Io),
            Err(_) => return Err(ControlReadError::Io),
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
