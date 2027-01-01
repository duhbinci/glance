# Windows helper: media and system over USB

The PC that plays music runs the Glance helper for Windows. It reads the Windows media session and
system figures itself (no relay) and reaches the phone over the USB cable only, through
`adb reverse`. This file is the contract between the four parts built in parallel; change it first
if a part needs something different.

| Part | Owner files | Crate / feature |
| --- | --- | --- |
| win-media | `shared/helper/src/modules/media_windows.rs` | `glance-helper-core`, `modules-windows` |
| win-system | `shared/helper/src/modules/system_windows.rs` | `glance-helper-core`, `modules-windows` |
| win-helper | everything under `windows/` | `glance-helper-windows` (binary `glance-helper`) |
| phone | `android/src/**` (Rust), `android/ui/**` only if a property is missing | `glance-android` |

Shared scaffolding (feature flags, dependencies, `modules/mod.rs`, workspace member) is already in
place. Each part edits only its own files; anything else is a change to this contract.

## Where the data comes from (same sources as PhoneBox's Windows agent)

- Media: the Windows media session, `Windows.Media.Control`
  (`GlobalSystemMediaTransportControlsSessionManager`), through the `windows` crate. Same API as
  `phonebox-config/server/relay-rs/src/media/windows.rs`, which is the reference implementation to
  port (read it; do not depend on that crate).
- Volume: Windows Core Audio, default render endpoint (`IMMDeviceEnumerator` →
  `IAudioEndpointVolume`), through the `windows` crate.
- CPU, memory, disks, network: Win32 APIs (`GetSystemTimes`, `GlobalMemoryStatusEx`,
  `GetLogicalDrives` + `GetDiskFreeSpaceExW` for fixed drives, `GetIfTable2` for byte counters).
- GPU: `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu
  --format=csv,noheader,nounits` when it exists (no window: `CREATE_NO_WINDOW`); otherwise the
  GPU fields are null. No LibreHardwareMonitor.

## Module `media` (win-media)

`pub struct MediaModule` with `pub fn new() -> Result<MediaModule, String>` and
`impl glance_helper_core::Module`.

- `info()`: id `media`, topics `media`, `media.cover` and `media.levels`, actions (id → label):
  `previous` → Previous, `play_pause` → Play or pause, `next` → Next,
  `volume_up` → Volume up, `volume_down` → Volume down, `mute` → Mute.
- `action_permission()`: `ActionPermission::Media`.
- `run()`: while `media` is wanted, publish about once a second (and right after any action) with
  TTL 5 s. Publish `media.cover` only when the track changes (TTL 10 min).
- Volume steps are 5 points (0.05), clamped to 0..1. `mute` toggles.
- WinRT calls block: run them on `tokio::task::spawn_blocking` or a dedicated thread with COM
  initialised (`CoInitializeEx`, multithreaded) on that thread.

Topic `media` value (camelCase, every field present, null when unknown):

```json
{
  "source": "Apple Music",
  "title": "Song",
  "artist": "Artist",
  "album": "Album",
  "playing": true,
  "positionMs": 61000,
  "durationMs": 215000,
  "volume": 0.42,
  "muted": false,
  "trackId": "sha-like stable string for this title/artist/album"
}
```

With no session: `{"source": null, "title": null, "artist": null, "album": null,
"playing": false, "positionMs": null, "durationMs": null, "volume": <endpoint volume>,
"muted": <bool>, "trackId": null}`.

`source` is a friendly app name from the session's `SourceAppUserModelId` (for example
`AppleInc.AppleMusicWin_...` → `Apple Music`, `Spotify.exe` → `Spotify`, `chrome.exe` → `Chrome`,
`msedge.exe` → `Edge`, otherwise the id with any `!App`/`.exe`/publisher suffix trimmed).
Position: the timeline's position plus the time since `LastUpdatedTime` while playing.

Topic `media.cover` value: `{"trackId": "...", "jpeg": "<base64>"}`, the session thumbnail
decoded and resized to at most 320×320, re-encoded as JPEG quality 80, base64 at most 96 KB;
`{"trackId": ..., "jpeg": null}` when there is no thumbnail.

### Topic `media.levels`

A loudness profile of the current track, for drawing it as a mountain range:

```json
{"track": "0123456789abcdef", "title": "Song", "bins": [null, 41, 57]}
```

`bins` always has exactly 120 entries (shortened above). Entry `floor(position / duration * 120)`
is the average loudness heard during that part of the track, an integer 0..100 (the peak level
on a scale from -48 dB to 0 dB), or null when not heard yet. A later pass over a part blends in
(70 % old, 30 % new). `title` is the same string as in `media`; `track` is a hash of title,
artist and duration in whole seconds (it is not `media`'s `trackId`).

- Source: WASAPI `IAudioMeterInformation` peak numbers only. No capture or loopback stream is
  opened and no audio sample is read. The meters of the playing app's own audio sessions (on any
  active output) are used when its process can be matched to the session's
  `SourceAppUserModelId` (package family for packaged apps, else program name); system volume
  does not affect these. Otherwise the default output's meter is used, which includes every
  other sound on that output. Firefox's id is a hash, so it always uses the default output.
  Silence caused by mute or zero volume is ignored.
- Sampled about every 100 ms only while a phone wants `media.levels`, the track is playing and
  it lasts at least 30 s. While it is wanted but nothing qualifies, the media session is looked
  at once a second and no meter is read. Unwanted: no polling.
- Published at once when the track changes (all null if new), at most every 4 s while bins
  change, and every 5 minutes otherwise; TTL 10 min. Nothing is published without a track of
  30 s or more.
- The last 200 profiles are kept in `media-levels.json` in the data folder (hashes and bins, no
  titles), written at most once a minute, on track change and when the topic stops being wanted.
  A missing or corrupt file starts empty.
- Like `media`, any paired phone may subscribe; no `media` permission is needed to read it.

## Module `system` (win-system)

`pub struct WindowsSystemModule` with `pub fn new() -> Result<WindowsSystemModule, String>` and
`impl glance_helper_core::Module`. Id `system`, topic `system`, no actions
(`action_permission()` → `ActionPermission::Actions`). Publish every 2 s while wanted, TTL 10 s.

The value keeps the Linux module's shape (the phone already parses it) and adds GPU fields:

```json
{
  "host": "MY-PC",
  "uptimeSec": 12345.0,
  "load1": null,
  "cpuPercent": 23.5,
  "memory": {"usedBytes": 0, "totalBytes": 0},
  "temperatureC": null,
  "network": {"interface": "Ethernet", "downBytesPerSec": 0, "upBytesPerSec": 0},
  "disks": [{"label": "C:", "usedBytes": 0, "totalBytes": 0}],
  "gpu": {"name": "NVIDIA GeForce RTX 4070", "percent": 12.0, "temperatureC": 48.0,
          "vramUsedBytes": 0, "vramTotalBytes": 0}
}
```

`gpu` is null when `nvidia-smi` is missing or fails. CPU percent comes from two `GetSystemTimes`
samples; network rates from two `GetIfTable2` samples of the busiest up, non-loopback interface.
The first sample after start may have null `cpuPercent` and rates.

## Tray app `glance-helper` (win-helper)

The Windows helper is a tray app with no command line (`#![windows_subsystem = "windows"]`). It
looks and behaves like Image64's tray: an icon in the notification area, a right-click menu, and
one window with a side bar that hides instead of closing.

- **Start.** Run `glance-helper.exe`. "Start with Windows" (HKCU Run, value `"<exe>" --tray`) is
  turned on the first time it runs. Only one copy runs per Windows session (named mutex
  `Local\GlanceHelper.SingleInstance`); starting it again opens the running copy's window. Hidden
  flags: `--console` attaches a console and mirrors the log there (for debugging); `--tray` is the
  same as no flag.
- **Files.** Data folder `%LOCALAPPDATA%\Glance\helper` (pairings, aliases, lock). Config
  `%APPDATA%\Glance\helper.toml`, created with defaults on first run and written by the Settings
  page: `name` (default computer name), `port` (default 47801), `adb` (path, default `adb` on PATH),
  `adb_enabled`, `paused`, `claude_tap_file`, `codex_sessions_dir` (set by hand), and `[modules] media` / `system`.
- **What it runs.** The helper listens on `127.0.0.1:<port>` only (USB only: no mDNS, no LAN
  address) with the `media` and `system` modules (a module that fails to start is logged and
  skipped), plus `claude_usage` and `codex_usage`, which always run and publish nothing until
  their files exist. Every 5 s it runs `adb devices` and keeps `adb reverse tcp:<port> tcp:<port>` in place
  for each ready phone, and removes the reverses it added on exit. All `adb` processes use
  `CREATE_NO_WINDOW`.

### Tray icon and menu

The icon comes from `assets/icons` like those of the other apps. Its tooltip reads
"Glance Helper – N phones · USB ok/off" (N connected phones; "· paused" when sharing is paused).
A click opens the window. The right-click menu:

| Item | What it does |
| --- | --- |
| **Open Glance Helper** (default) | Opens the window |
| Pair a phone… | Opens the Pair a phone page |
| Send secret… | Opens the Send a secret page |
| USB (adb reverse), check item | Turns the `adb reverse` loop on or off (saved in the config) |
| Phone: connected via USB / not connected | Status line (disabled) |
| Pause sharing, check item | Stops listening and drops phone connections until unchecked (saved in the config) |
| Start with Windows, check item | Adds or removes the HKCU Run entry |
| Settings… | Opens the Settings page |
| Open logs | Opens the Log page |
| Open config folder | Opens `%APPDATA%\Glance` in Explorer |
| Exit | Stops the helper (waits up to 10 s) and removes the icon |

### Window

Drawn by Slint (`shared/helper-ui/ui/helper.slint`, filled by `windows/src/ui/window.rs`), in light or dark
like Windows. The side bar lists the pages; the card under it says whether the helper is sharing,
what the USB connection does or the last error, and has **Pause sharing**. Escape or the close
button hides the window. `GLANCE_HELPER_PREVIEW=<folder> cargo test -p glance-helper-windows`
writes a picture of every page to that folder.

- **Phones.** Paired phones with their connection and what they may do. **Rename** sets a local
  alias on this PC only (`aliases.json`); an empty name brings back the phone's own. **Unpair** asks first,
  then removes the phone and drops its connections.
- **Pair a phone.** See the pairing flow below.
- **Send a secret.** Choose the target (all phones that receive secrets, or one of them) and the
  kind: OpenCode Go API key, GitHub token, Calendar link (ICS), CalDAV account (adds Server and
  Username), Claude key, or Other (Name is then the identifier, for example `weather.api-key`).
  Otherwise Name is an optional label shown on the phone. The value is masked unless shown, and is
  cleared as soon as it is sent; **Send** stays off until every phone has answered (up to two
  minutes). Each phone's answer is listed.
- **Stored secrets.** Names with the last four characters. Showing one asks Windows Hello.
- **Settings.** Switches for music, system load, USB and Start with Windows; name, port, adb path
  and Claude usage file. **Save** validates, writes `helper.toml` and restarts the helper with it.
  If the helper could not start (for example because the port is taken), the window opens on this
  page and Save starts it.
- **Log.** The last 2000 lines, newest first. Copy all, Clear, and Open folder (the data folder; the
  log itself is kept in memory only).

### Pairing flow

1. Connect the phone with a USB cable. The side bar shows "1 phone on USB".
2. Open **Pair a phone** and choose what the phone may do: Music, Shortcuts, and **Receive
   secrets** (off by default), which lets this PC send API keys, tokens, calendar links and CalDAV
   logins; the phone still asks before storing each one. The phone can always view figures. To
   change these later, unpair the phone and pair again.
3. Click **Show pairing code**. The page shows a QR code, the code, the address
   `127.0.0.1:<port>` and a countdown to expiry. Scan the QR in Glance on the phone, or type the
   code and address. **Cancel** closes the code.
4. When the phone pairs, the page shows "Paired with <name>" and the phone appears under Phones. The code is shown on screen only and is never logged.

## Phone (phone)

- Subscribe to `media` and `media.cover` as well as the current topics.
- Music page: fill `music-source`, `-title`, `-artist`, `-album`, `-playing`, `-has-track`,
  `-progress` (position/duration), `-position` and `-duration` (`m:ss`), `-volume` from the
  `media` topic of the selected helper; advance the position locally between updates while
  playing. Show "Nothing playing" when `title` is null. Cover: decode `media.cover` JPEG into the
  page's cover image if the page has an image property; if it has none, leave the cover alone and
  note it.
- The Music buttons (prev, play, next, volume up/down) send helper commands with
  `glance_client::Connection::command(module "media", action <id>)` through a new
  `ManagerHandle` method; they need the helper's `media` permission, so show nothing new when it
  is missing (buttons do nothing).
- System page: read the new `gpu` object (name, percent, temperature, VRAM) into the GPU and VRAM
  tiles instead of "Not reported".
- Pairing to `127.0.0.1:<port>` must work with the existing typed pairing (loopback address
  allowed). If the address parser rejects loopback, allow it.

## Settings kept for a phone

A helper whose `welcome` has `"settingsBackup": true` keeps the phone's settings, so that they
survive a reinstall. The phone must not send `settings_backup` to any other helper: older ones
close the connection on it.

- Phone → helper `{"type":"settings_backup","device":"Xiaomi 211033MI","settings":{…}}` keeps them
  (an object of at most 12 KiB) in `phone-settings/<phone id>.json`. The file outlives the pairing;
  the newest 64 are kept.
- The same message without `settings` asks for them. The helper answers
  `{"type":"settings_offer","settings":{…},"savedAt":1798675800}` with the newest ones of that make
  and model, leaving out other phones that are connected, or without `settings` when it has none.
- After every pairing the phone asks first and sends nothing until the user chose **Restore** or
  **Keep current**, so a new install cannot replace what was kept.
- Never included: API keys, calendar accounts, pairings, the phone's position and the address
  updates come from. The phone ignores the last two in an offer as well.

## Provisioning secrets to the phone (provision)

The user, at the PC, sends an API key, token, calendar URL or CalDAV login to a paired phone from
the tray app's **Send secret** window. The value travels only over the existing helper→phone
WebSocket, which is TLS with the helper certificate pinned at pairing; nothing new is opened and
nothing goes through a third party.

### Permission

- New grant `provision`, separate from `Permissions` (kept unchanged so older phones and builds
  still compile and parse): stored per phone as `provision: true` in `helper.json` (missing means
  false, so existing pairings never receive secrets).
- Granted only at pairing: `HelperHandle::open_pairing_with(permissions, provision: true, ..)`
  (the Pair tab's "Can receive secrets" check box).
  To change it, revoke and pair again.
- The helper never sends a `provision` message to a connection whose phone lacks the grant; such
  phones are reported as `NotPermitted`.

### Wire messages (protocol version stays 1; additive)

Helper → phone:

```json
{"type":"provision","id":12,"schema":1,
 "item":{"kind":"caldav","server":"https://dav.example/","username":"me"},
 "name":"Work","value":"<secret>","replace":true,"requiresConfirmation":true}
```

- `item.kind`: `opencode_api_key`, `github_token`, `claude_api_key`, `calendar_ics_url`,
  `caldav` (+ `server` ≤ 2048 bytes, `username` ≤ 256 bytes; `value` is the password),
  `generic` (+ `name`, an identifier like `weather.api-key`). Unknown kinds decode as
  `ProvisionKind::Unknown`; the phone should refuse them.
- `schema`: item schema version (`PROVISION_SCHEMA` = 1), so items can grow without a protocol bump.
- `value`: 1 to 8192 bytes (`MAX_PROVISION_VALUE_BYTES`). Calendar URLs are treated as secrets.
- `name`: optional display label (1 to 64 characters, no control characters).
- `requiresConfirmation`: always true from this helper (defaults to true when missing).

Phone → helper:

```json
{"type":"provision_result","id":12,"ok":false,"error":"declined by user"}
```

`error` ≤ 256 characters and must never contain the value. Answers for ids the connection did not
send are ignored. Old phones decode `provision` as `ServerMessage::Unknown` and ignore it; the
helper then reports `NoAnswer` after 120 s (`PROVISION_TIMEOUT`). A phone only sends
`provision_result` to a helper that sent `provision`, so old helpers never see it.

Once a phone has stored the value, the tray app keeps a copy under the data folder
(`secrets\<name>.dpapi`, encrypted with DPAPI for the Windows account). **Stored secrets** lists
and removes them.

### Helper API (for the tray app)

`windows/src/provision.rs`, in process with the running helper:

- `list_devices(&HelperHandle) -> Vec<DeviceInfo { id, name, permissions, provision, connected }>`
- `send_provision(&HelperHandle, kind, name, value: Zeroizing<String>, replace, device: Option<&Ident>)
  -> Result<Vec<ProvisionOutcome>, ProvisionError>`; `device = None` sends to every paired phone.
- `send_calendar_url(&HelperHandle, url: Zeroizing<String>, device)` convenience.
- Per-phone `ProvisionStatus`: `Stored`, `Rejected(reason)`, `NotPermitted`, `NotConnected`,
  `NoAnswer`. `ProvisionError`: `Invalid` (bad kind/name/size; nothing sent), `UnknownDevice`,
  `NoPhones`, `State`.
- Core: `HelperHandle::provision(ProvisionRequest, Option<&Ident>)`, `HelperHandle::is_connected`.
  At most 4 pending provisions per connection.

### Phone side

`glance_client`: `ProvisionEvent::from_message(ServerMessage)` turns a message from
`Connection::next()` into an event; `Connection::provision_result(id, Ok(()) | Err(reason))` sends
the answer. The app must show kind, name and helper name and ask the user before storing, store
the value only in its encrypted secret store (never in plain settings or logs), and answer
`Err("declined by user")` on cancel or `Err("unsupported item")` for unknown kinds.

### Security notes

- Confidentiality and integrity come from the pinned TLS session; a phone paired to a different
  certificate cannot connect. The control channel is not used for secrets.
- Values are wrapped in `SecretText` (debug output redacted, zeroized on drop) and taken from the
  UI as `Zeroizing<String>`. Copies inside serde_json and TLS buffers are not zeroized.
- Logs carry only phone id, kind, value length and result status, never the value or name.
- The tray UI should take values from a masked field (never a command line or file path) and clear
  the field after sending.
