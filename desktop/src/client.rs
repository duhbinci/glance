//! Talks to the running helper through its control socket: one JSON line each way.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use glance_protocol::Permissions;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const LIMIT: Duration = Duration::from_secs(6);

/// Why a request came to nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No helper answers on the socket.
    Gone,
    /// The helper refused, in its own words.
    Said(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gone => f.write_str("the helper is not running"),
            Self::Said(text) => f.write_str(text),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub connected_phones: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Phone {
    pub id: String,
    pub name: String,
    pub permissions: Permissions,
    #[serde(default)]
    pub connected: bool,
}

#[derive(Deserialize)]
struct Devices {
    devices: Vec<Phone>,
}

#[derive(Deserialize)]
struct Log {
    lines: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub uri: String,
    pub remaining_ms: u64,
}

/// How an open pairing code ended.
#[derive(Clone, Debug, Deserialize)]
pub struct Outcome {
    pub status: String,
    #[serde(default)]
    pub name: String,
}

/// One connection.
pub struct Control(BufReader<UnixStream>);

impl Control {
    pub fn open(socket: &Path, request: &Value) -> Result<Self, Trouble> {
        let mut stream = UnixStream::connect(socket).map_err(|_| Trouble::Gone)?;
        let gone = |_| Trouble::Gone;
        stream.set_read_timeout(Some(LIMIT)).map_err(gone)?;
        stream.set_write_timeout(Some(LIMIT)).map_err(gone)?;
        stream
            .write_all(format!("{request}\n").as_bytes())
            .map_err(gone)?;
        Ok(Self(BufReader::new(stream)))
    }

    /// The next answer.
    pub fn next<T: DeserializeOwned>(&mut self) -> Result<T, Trouble> {
        let mut line = String::new();
        match self.0.read_line(&mut line) {
            Ok(count) if count > 0 => {}
            _ => return Err(Trouble::Gone),
        }
        let odd = |_| Trouble::Said("the helper sent an odd answer".to_string());
        let value: Value = serde_json::from_str(&line).map_err(odd)?;
        if value["ok"] != json!(true) {
            let text = value["error"].as_str().unwrap_or("the helper refused");
            return Err(Trouble::Said(text.to_string()));
        }
        serde_json::from_value(value).map_err(odd)
    }

    /// Another handle on the connection, to end it from elsewhere.
    pub fn handle(&self) -> Option<UnixStream> {
        self.0.get_ref().try_clone().ok()
    }

    /// Lets the next answer take as long as it needs.
    pub fn wait_forever(&self) {
        let _ = self.0.get_ref().set_read_timeout(None);
    }
}

fn ask<T: DeserializeOwned>(socket: &Path, request: &Value) -> Result<T, Trouble> {
    Control::open(socket, request)?.next()
}

pub fn status(socket: &Path) -> Result<Status, Trouble> {
    ask(socket, &json!({"cmd": "status"}))
}

pub fn phones(socket: &Path) -> Result<Vec<Phone>, Trouble> {
    ask::<Devices>(socket, &json!({"cmd": "devices"})).map(|answer| answer.devices)
}

pub fn log(socket: &Path) -> Result<Vec<String>, Trouble> {
    ask::<Log>(socket, &json!({"cmd": "log"})).map(|answer| answer.lines)
}

pub fn revoke(socket: &Path, id: &str) -> Result<(), Trouble> {
    ask::<Value>(socket, &json!({"cmd": "revoke", "id": id})).map(|_| ())
}

/// Checks the settings file and starts the helper again with it.
pub fn restart(socket: &Path) -> Result<(), Trouble> {
    ask::<Value>(socket, &json!({"cmd": "restart"})).map(|_| ())
}

/// Opens a pairing code, which lasts as long as the connection.
pub fn pair(socket: &Path, media: bool) -> Result<(Control, Offer), Trouble> {
    let permissions = Permissions {
        view: true,
        media,
        actions: false,
    };
    let request = json!({"cmd": "pair", "permissions": permissions});
    let mut control = Control::open(socket, &request)?;
    let offer = control.next()?;
    control.wait_forever();
    Ok((control, offer))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn reads_answers_and_refusals() {
        let path = std::path::PathBuf::from(format!("/tmp/glance-window-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(status(&path).unwrap_err(), Trouble::Gone);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in [
                r#"{"ok":true,"devices":[{"id":"p1","name":"A","permissions":{"view":true}}]}"#,
                r#"{"ok":false,"error":"unknown device id"}"#,
            ] {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                asked.push(line);
                writeln!(reader.get_mut(), "{answer}").unwrap();
            }
            asked
        });
        let found = phones(&path).unwrap();
        assert_eq!(found[0].name, "A");
        assert!(!found[0].connected);
        assert_eq!(
            revoke(&path, "p1").unwrap_err(),
            Trouble::Said("unknown device id".into())
        );
        let asked = server.join().unwrap();
        assert!(asked[1].contains("\"revoke\""));
        let _ = std::fs::remove_file(&path);
    }
}
