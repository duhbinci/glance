# Windows helper runtime API (WP-D1)

This is what the tray UI (WP-D2) codes against. The source of truth is `windows/src/runtime.rs`.

## Notes before wiring the UI

- **Module declarations:** `app.rs` currently declares `runtime`, `logbuf`, `secrets` and `autostart` with `#[path]`. Move them into `main.rs` (`mod runtime; mod logbuf; mod secrets; mod autostart;`) and delete the `#[path]` block from `app.rs`.
- **Rename** is a local alias stored in `<data_dir>\aliases.json`. Helper-core has no phone rename.
- **Pause** stops the whole runtime: no Devices events, no pairing, revoke or rename. `OpenPairing` returns `Error`, and `SendSecret` returns a `SecretResult` with `error` set.
- **Logging:** `Pairing` carries the one-time code, so never log events wholesale. `RuntimeCommand`'s `Debug` output redacts secret values.
- **`adb.rs`:** `reverse_loop` takes `report: AdbReport` (`Arc<dyn Fn(Vec<(String, bool)>, Option<String>) + Send + Sync>`).

## Start and stop

```rust
pub fn start(config: Config, events: impl Fn(RuntimeEvent) + Send + Sync + 'static) -> Result<RuntimeHandle, Error>
RuntimeHandle::send(&self, RuntimeCommand) -> bool      // false if already stopped
RuntimeHandle::shutdown(self, Duration) -> bool         // sends Shutdown and joins; false on timeout
```

- `start` fails if the config is invalid, if `helper.lock` is already held, or if the port can't be bound.
- Call `logbuf::init` first.
- The event callback runs on runtime threads and must not block: post a window message and return.
- Dropping the handle queues Shutdown.

## Commands

| Command | Answer |
|---|---|
| `OpenPairing { allow_media, allow_actions, allow_provision }` | `Pairing`, then `PairingDone` or `PairingCancelled` |
| `CancelPairing` | `PairingCancelled` |
| `Revoke(Ident)` | `Devices`; `Error` if the id is unknown |
| `Rename(Ident, String)` | `Devices`; an empty name removes the alias |
| `SendSecret { kind, name, value: Zeroizing<String>, replace, device: Option<Ident> }` | `SecretResult`, after up to 2 minutes. `device: None` means every paired phone. |
| `SetPaused(bool)` | `Paused`, plus `Started` on resume |
| `SetAdbEnabled(bool)` | `AdbState` |
| `Reload(Config)` | Restarts everything. The UI saves the file itself with `config::save_config`. A different `data_dir` is ignored. |
| `Shutdown` | `Stopped` |

## Events

| Event | Fields | When |
|---|---|---|
| `Started` | `listen: SocketAddr` | On start, on resume and after a reload. |
| `Pairing` | `code` (`XXXX-XXXX-XXXX`), `address`, `expires_at` (Unix ms), `qr_payload` (`glance:` URI) | A pairing code was opened. |
| `PairingDone` | `device: DeviceInfo` | A phone paired; a `Devices` event follows. |
| `PairingCancelled` | | The code was cancelled, expired, or sharing was paused. Not sent when a newer code replaced it. |
| `Devices` | `Vec<DeviceInfo{id, name, permissions, provision, connected}>` | Polled every 2 s; sent only on change. |
| `AdbState` | `devices: Vec<(serial, reversed)>`, `error` | When the adb state changes. |
| `SecretResult` | `results: Vec<SecretOutcome{device_id, device_name, status}>`, `error` | When a `SendSecret` finishes. |
| `Paused` | `bool` | When sharing is paused or resumed. |
| `Log` | `String` | Each new log line. |
| `Error` | `String` | A command failed. |
| `Stopped` | | Always the last event. |

`SecretStatus` is `Stored | Rejected(String) | NotPermitted | NotConnected | NoAnswer`.

## Other modules

- **`config.rs`:** fields `adb_enabled`, `modules { media, system }`, `claude_tap_file`, `codex_sessions_dir` and `paused`. Also `Config::with_defaults`, `save_config` (atomic write), `validate` and `valid_name`.
- **`secrets.rs`:** DPAPI `protect` / `unprotect`, plus `save_secret`, `load_secret`, `delete_secret` and `list_secrets`, stored as `<data_dir>\secrets\<name>.dpapi`.
- **`autostart.rs`:** `is_enabled`, `enable`, `disable` and `enable_on_first_run(data_dir)`. The Run value is `"<exe>" --tray`.
- **`logbuf.rs`:** keeps 2000 lines. `global()`, `init(to_stderr)`, `set_forward`, `lines()` and `clear()`.
