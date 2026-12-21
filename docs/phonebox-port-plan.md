# PhoneBox port and Windows tray plan

This plan was made by reading the code; nothing was run. It covers GL-7 (tray app), GL-11 (Linux helper) and GL-12 (retire PhoneBox). Progress is tracked in [../TODO.md](../TODO.md).

## What Glance already has, so is not ported

- **Weather:** `android/src/weather.rs`.
- **Calendar:** `android/src/calendar_source.rs`. The phone fetches calendars itself; the helper only sends the URLs as secrets.
- **Linux helper:** `linux/` with modules `system` and `docker`, plus a Dockerfile, compose and config examples.
- **Empty pages:** Claude, Sessions and Ship have structs in `android/src/work.rs` but show an empty state. The new topics fill those structs.

## PhoneBox verdicts

| Source | Verdict |
|---|---|
| feeder-rs `stats.rs`: `sys` | Drop. Covered by system and docker. |
| feeder-rs `stats.rs`: `qbit` | Port to a new module `downloads` (qBittorrent WebUI API v2). |
| feeder-rs `stats.rs`: `arr` | Port to a new module `media_library` (Sonarr/Radarr v3, topics `activity` and `upcoming`). |
| feeder-rs `claude.rs` + relay-rs `usage.rs` | Port to a shared module `claude_usage` (topic `ai.claude`, reads the status-line tap file). |
| feeder-rs `sources.rs`: GitHub | Port to a shared module `github` (topics `ship` and `work`). |
| releases, relay, service, weather, calendar, sky, phonebox, deploy, config, run, log, json | Drop. Copy only the `*_FILE` secret pattern. |
| relay-rs media | Drop; already ported as `media_windows`. |
| relay-rs tray.rs | Reuse the ideas only: icon drawn from RGBA, autostart turned on at first run through a marker file. Not the code. |
| relay-rs secret.rs | Replace with DPAPI. |
| relay-rs update.rs | Optional later: "Check for updates". |
| prompt, relay, log | Drop. |
| scripts/claude-usage-tap.sh / .ps1 | Keep, in glance/scripts/. New default path is `~/.local/state/glance/claude-usage.json`. |

## Topic shapes

Fields are camelCase, times are Unix milliseconds, and an unknown value is null.

```json
// downloads
{"configured":true,"downBps":0,"upBps":0,"active":[{"name":"","progress":0.5,"downBps":0,"etaSec":null,"state":"downloading"}],"error":null}
// activity / upcoming
{"items":[{"title":"","sub":"","at":0,"kind":"tv|movie|err","source":"sonarr|radarr"}]}
// ai.claude
{"label":"server","at":0,"fiveHour":{"pct":23.5,"resetsAt":0},"weekly":{"pct":40,"resetsAt":0}}
// ship
{"shipped":[{"title":"","repo":"o/r","number":1,"at":0,"deploy":"none|running|ok|failed"}],"failed":[{"name":"","repo":"","branch":"","at":0}],"error":null}
// work
{"sessions":[],"github":{"reviewRequests":[{"title":"","repo":"","number":0,"ci":"pass|fail|pending|none"}],"myPrs":[{"title":"","repo":"","number":0,"review":"approved|changes|pending","ci":""}],"error":null}}
```

## Linux deployment

- **Docker first.** Extend `linux/compose.example.yaml` with `network_mode: host`, read-only `/proc` and `/sys`, the tap folder mounted read-only, Docker secrets, and a socket proxy.
- **systemd as an alternative.** A new `linux/glance-helper.service` with `DynamicUser`, `StateDirectory`, `LoadCredential` for each secret, `ProtectSystem=strict` and `Restart=on-failure`.
- **Config.** Secrets are never written into the TOML. It only names a `*_file` path.

## Windows tray app

- **No CLI.** The binary uses `#![windows_subsystem = "windows"]` and keeps only a hidden `--console` flag for debugging.
- **Tray menu.** "Open Glance Helper" (the default item), then:
  - Pair a phone…
  - Send secret…
  - USB (adb reverse), a check item, plus a status line
  - Pause sharing
  - Start with Windows
  - Settings…
  - Open logs
  - Open config folder
  - Exit
- **One window with tabs,** laid out like Image64's HistoryForm: a list on the left, details on the right, a row of buttons and a status bar.
  - **Devices:** ListView, with Revoke, Rename and Refresh.
  - **Pair:** QR code, the code in a large font, and a countdown.
  - **Send secret:** device, kind, a masked value field, and CalDAV fields when needed.
  - **Settings:** name, port, adb path, the modules to run, and the tap file path.
  - **Logs:** the recent log lines.
- **Win32.**
  - `Shell_NotifyIconW` v4, re-added when Explorer restarts (TaskbarCreated). The icon is drawn with `CreateIconIndirect`.
  - Common controls v6 through an embedded manifest, with per-monitor DPI awareness (PerMonitorV2).
  - Dark title bar and dark list view. The menus stay light.
  - Single instance through a named mutex: a second launch tells the first to open its window.
  - "Start with Windows" through the HKCU Run key.
- **Runtime.** The helper runs in tokio on its own thread (`runtime::start` returns a `RuntimeHandle`). The UI sends commands to it, and it sends events back by posting a window message. The adb reverse loop is a task inside the runtime.
- **File layout.** `windows/src/`:
  - main.rs, runtime.rs, adb.rs, config.rs, control.rs, secrets.rs (DPAPI), autostart.rs, logbuf.rs
  - ui/: mod.rs, tray.rs, main_window.rs, devices.rs, pair.rs, send_secret.rs, settings.rs, logs.rs, icon.rs, qr.rs
  - Outside src: build.rs and res/app.manifest

## Work packages, with no file overlap

| Package | Scope | Files |
|---|---|---|
| WP-E | Secret transfer protocol and its Rust API | shared/protocol, shared/client (in progress) |
| WP-A | helper-core scaffolding: `modules-common` feature, module declarations, docs/linux-helper.md | shared/helper/Cargo.toml, modules/mod.rs |
| WP-B1 | downloads | modules/downloads.rs |
| WP-B2 | media_library | modules/media_library.rs |
| WP-B3 | claude_usage, and moving the tap scripts | modules/claude_usage.rs, scripts/ |
| WP-B4 | github | modules/github.rs |
| WP-C | Linux binary and deployment | linux/** |
| WP-D1 | Windows runtime refactor (owns the command and event enums) | windows/src/runtime.rs, config.rs, secrets.rs, logbuf.rs, autostart.rs, windows/Cargo.toml |
| WP-D2 | Windows UI | windows/src/ui/**, main.rs, build.rs, windows/res/** |
| WP-F | Phone: parse ai.claude, work, ship, downloads, activity and upcoming | android/** |
| WP-G | Cleanup: copy LICENSE-PhoneBox and places.json, then the user scraps phonebox-config | docs, licenses |

**Order:**
1. E and A first.
2. Then B1–B4, C, D1 and F in parallel.
3. D2 once D1's enums are fixed.
4. G last.

## Keep before scrapping PhoneBox

- `server/relay-rs/LICENSE-PhoneBox` (MIT). It must ship with code derived from relay-rs, which includes `media_windows`.
- `scripts/claude-usage-tap.*`.
- `config/places.json`. Check it against `android/src/places.rs` first.
- The secret names in `compose.yaml`.
- On the server: move the real `.env` values into secret files, then remove the phonebox containers and volumes and `phonebox.service`.
