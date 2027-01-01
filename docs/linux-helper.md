# Linux helper: modules, config and deployment

The Linux helper runs on the machine that is watched (a home server, usually) and sends what it
collects to the phone. It is the `glance-helper` binary in `linux/`, built on
`glance-helper-core`, the same crate the Windows helper uses. Modules that do not touch an OS API
are shared (`modules-common`); Linux-only modules are gated by `modules-linux`.

This file is the contract for the Linux helper. The modules and the binary share the same module
ids and topics, and the config parser accepts every section shown below.

| Part | Owner files | Crate / feature |
| --- | --- | --- |
| common modules | `shared/helper/src/modules/claude_usage.rs`, `codex_usage.rs`, `github.rs` | `glance-helper-core`, `modules-common` |
| downloads | `shared/helper/src/modules/downloads.rs` | `glance-helper-core`, `modules-linux` |
| media library | `shared/helper/src/modules/media_library.rs` | `glance-helper-core`, `modules-linux` |
| linux helper and deployment | everything under `linux/` | `glance-helper` (binary `glance-helper`) |

## Feature flags

- `modules-common`: HTTP client for OS-neutral modules, using the workspace's `hyper`,
  `hyper-util` and `http-body-util` over `rustls` (no `native-tls`).
- `modules-linux`: `modules-common` plus `rustix`.
- `modules-windows`: `modules-common` plus `windows`, `image` and `base64`.

## Modules and topics

| Module id | Feature | Topics | Data source |
| --- | --- | --- | --- |
| `system` | `modules-linux` | `system` | `/proc`, `/sys` |
| `docker` | `modules-linux` | `docker` | read-only Docker socket proxy |
| `downloads` | `modules-linux` | `downloads` | qBittorrent WebUI API v2 |
| `media_library` | `modules-linux` | `activity`, `upcoming` | Sonarr/Radarr v3, or Mediarium |
| `claude_usage` | `modules-common` | `ai.claude` | Claude status-line tap file |
| `codex_usage` | `modules-common` | `ai.codex` | Codex CLI session transcripts |
| `ai_activity` | `modules-common` | `ai.activity` | Claude Code and Codex session transcripts |
| `github` | `modules-common` | `ship`, `work` | GitHub API |
| `custom` | `modules-linux` | `custom` (or the configured topic) | any JSON file |

Every module implements `glance_helper_core::Module`: `info()` returns its id, topics and
actions; `run()` publishes only while a phone subscribes. Modules without actions use
`ActionPermission::Actions` and keep the default refusal for actions.

## Topic shapes

Fields are camelCase, times are Unix milliseconds, and an unknown value is null. Copied from
[phonebox-port-plan.md](phonebox-port-plan.md):

```json
// downloads
{"configured":true,"downBps":0,"upBps":0,"active":[{"name":"","progress":0.5,"downBps":0,"etaSec":null,"state":"downloading"}],"error":null}
// activity / upcoming
{"items":[{"title":"","sub":"","at":0,"kind":"tv|movie|err","source":"sonarr|radarr|mediarium","anime":false,"premiere":false}]}
// ai.claude
{"label":"server","at":0,"fiveHour":{"pct":23.5,"resetsAt":0},"weekly":{"pct":40,"resetsAt":0}}
// ai.codex
{"label":"Codex","at":0,"meters":[{"minutes":300,"pct":23.5,"resetsAt":0}]}
// ai.activity
{"day":"2026-12-29","tools":[{"id":"claude|codex","days":[[0,0,0,0]]}],"models":[{"id":"claude-opus-5-6","written":0}]}
// ship
{"shipped":[{"title":"","repo":"o/r","number":1,"at":0,"deploy":"none|running|ok|failed"}],"failed":[{"name":"","repo":"","branch":"","at":0}],"error":null}
// work
{"sessions":[],"github":{"reviewRequests":[{"title":"","repo":"","number":0,"ci":"pass|fail|pending|none"}],"myPrs":[{"title":"","repo":"","number":0,"review":"approved|changes|pending","ci":""}],"error":null}}
```

### `downloads` (WP-B1)

Id `downloads`, topic `downloads`, no actions. Poll qBittorrent every 5 s while wanted, TTL 20 s.
`configured` is false when no URL or password is configured; the other figures are then zero or
null and `error` says why. `error` is null after a good fetch, otherwise a short message without
credentials. `progress` is 0..1; `etaSec` is null when unknown; `state` is qBittorrent's state
text, trimmed.

### `activity` and `upcoming` (WP-B2)

Id `media_library`, topics `activity` and `upcoming`, no actions. Poll Sonarr/Radarr every 30 s
while wanted, TTL 90 s. `activity` lists recent grabs/imports (`/api/v3/history`); `upcoming`
lists calendar items (`/api/v3/calendar`). `kind` is `tv` for Sonarr, `movie` for Radarr and `err`
for an entry that could not be read; `source` names the server that produced the item. `at` is
the event or air time. `sub` is a short second line (episode code, quality or status).

`upcoming` holds every episode of the next 7 days, then only season premieres (180 days ahead) and
movies (365 days ahead), 40 entries at most. Episodes of one show released together are one entry
("S02E01 · One +7 more"). `anime` is Sonarr's series type; `premiere` marks the first episode of a
season, specials excluded. A movie is listed at its next release date with "In cinemas", "Digital"
or "Disc" in `sub`; movies that are already in the library are left out. Sonarr is asked for 30
days at a time, because it sends the whole series with every episode.

[Mediarium](https://github.com/rdborg/Mediarium) answers the same API under `/sonarr` and `/radarr`.
With `mediarium_url` set, each refresh asks Sonarr for shows and Radarr for movies first and turns to
Mediarium for the one that is not configured or does not answer, so no restart is needed after
switching between them. Its key must belong to an administrator; a read-only key is enough. Mediarium
knows one release date per movie, which is shown as "In cinemas".

### `ai.claude` (WP-B3)

Id `claude_usage`, topic `ai.claude`, no actions. Read the status-line tap file every 5 s while
wanted, TTL 30 s. Default path `~/.local/state/glance/claude-usage.json`; set `tap_file` when the
helper runs in Docker or systemd. `label` and `at` come from the tap document; `fiveHour` and
`weekly` carry `pct` (0..100) and `resetsAt` (Unix ms). When the file is missing or invalid,
publish nothing and retry; the phone drops the value after the TTL. The tap file is state, not a
secret, and is mounted read-only.

### `ai.codex`

Id `codex_usage`, topic `ai.codex`, no actions. Every 30 s while wanted, TTL 600 s. Plan limits
come from the `rate_limits` of the `token_count` events in the Codex CLI transcripts
(`sessions/YYYY/MM/DD/rollout-*.jsonl`). `meters` has one or two windows, shortest first;
`minutes` is the window length, `pct` is 0..100 and `resetsAt` is Unix ms (it may be past).
The 14 newest day folders are searched, the 20 most recently written transcripts are read
backwards (at most 4 MB each), and nothing is read again until a transcript changes. Nothing is
published without a reading from the last 31 days. An unchanged value is sent again every 5
minutes so that it does not expire. Only these fields leave the module; `auth.json` is never read.

`sessions_dir` defaults to `$CODEX_HOME/sessions`, else `~/.codex/sessions`; set it when the
helper runs in Docker or systemd, and mount it read-only. `label` defaults to `Codex`.

### `ai.opencode`

Id `opencode_usage`, topic `ai.opencode`, no actions. Every 2 minutes while wanted, TTL 600 s. Asks
`https://opencode.ai/inference/go/v1/usage` with the login OpenCode saved in `opencode.db`, which is
opened read-only, or with `OPENCODE_API_KEY`. The login is never renewed or sent anywhere else.
`meters` has one entry per window: `minutes`, `pct`, `resetsAt` (Unix ms or null) and `limited`.
After a failure nothing is published and the phone keeps the old figures with their age.

Without `[modules.opencode_usage]` it is on when `claude_usage` or `codex_usage` is. `data_dir`
defaults to OpenCode's own data folder; `enabled = false` turns it off.

### `ai.activity`

Id `ai_activity`, topic `ai.activity`, no actions; on when `claude_usage` or `codex_usage` is. Every
30 s while wanted, TTL 600 s. Counts from the transcripts in `~/.claude/projects` (or
`$CLAUDE_CONFIG_DIR/projects`) the Codex `sessions_dir`, and OpenCode's `opencode.db`. `days` has 7 entries in the computer's
time zone, oldest first, the last being `day`: `[written, read, replies, sessions]`, where `written`
is output tokens and `read` is input tokens including cached ones. `models` lists up to 4 models by
tokens written in those days. Each transcript is read once and then only from where it ended; a
reply repeated in several files counts once. Only counts and model ids leave the module: no text,
file names or project names. Without use in the last 7 days nothing is published.

### `ship` and `work` (WP-B4)

Id `github`, topics `ship` and `work`, no actions. Uses the login of the GitHub CLI
(`gh auth token`, asked before every fetch), or `token_file` where there is none, as on a server. Poll GitHub every 60 s while wanted, TTL
180 s. `ship` lists recently shipped pull requests with their deploy state (`none`, `running`,
`ok`, `failed`) and failed builds; `work` lists review requests and my open pull requests with
their CI and review state. `sessions` is reserved for the helper's session list and is `[]` until
one exists. `error` is null after a good fetch, otherwise a short message without the token.

## Config TOML

The helper reads `/etc/glance-helper/config.toml` by default (`run --config <path>` overrides it).
`linux/src/config.rs` rejects unknown keys, so every section below is parsed there.

```toml
name = "Home server"
listen = ["0.0.0.0:47800"]
advertise = ["192.0.2.10:47800"]
data_dir = "/data"

[modules.system]
proc = "/host/proc"
sys = "/host/sys"
interface = "eth0"
disks = [
  { label = "root", path = "/host/root" },
]

[modules.docker]
url = "http://127.0.0.1:2375"

[modules.custom]
path = "/data/custom.json"
# topic = "custom"

[modules.downloads]
url = "http://127.0.0.1:8080"
username = "admin"
password_file = "/run/secrets/qbittorrent-password"

[modules.media_library]
sonarr_url = "http://127.0.0.1:8989"
sonarr_api_key_file = "/run/secrets/sonarr-api-key"
radarr_url = "http://127.0.0.1:7878"
radarr_api_key_file = "/run/secrets/radarr-api-key"
# Asked where Sonarr or Radarr is left out or does not answer.
mediarium_url = "http://127.0.0.1:8264"
mediarium_api_key_file = "/run/secrets/mediarium-api-key"

[modules.claude_usage]
tap_file = "/tap/claude-usage.json"

[modules.codex_usage]
sessions_dir = "/codex/sessions"
# label = "Codex"

[modules.github]
# Leave out token_file to use the login of `gh auth login`.
token_file = "/run/secrets/github-token"
```

Secrets:

| Key | Holds |
| --- | --- |
| `modules.downloads.password_file` | qBittorrent password |
| `modules.media_library.sonarr_api_key_file` | Sonarr API key |
| `modules.media_library.radarr_api_key_file` | Radarr API key |
| `modules.media_library.mediarium_api_key_file` | Mediarium API key (administrator, read-only) |
| `modules.github.token_file` | GitHub token (optional) |

- Secrets are never written into the TOML; it only names a `*_file` path. The file is read once at
  startup, with trailing whitespace trimmed.
- A missing, unreadable or empty secret is logged as one warning naming the module and key (never
  the value), and the helper keeps running. The GitHub module is skipped entirely; for
  `media_library` only the server whose key file failed is skipped, while `downloads` stays
  registered and publishes `configured: false` with an `unconfigured` error.
- Logs never contain a secret value or a whole URL with userinfo. The token is not printed by
  `status` or `devices`.
- Secret files should be 0400 or 0440 and owned by the helper user (uid 65532 in the Docker
  image).

## Docker deployment

`linux/compose.example.yaml` already runs the helper with host networking, a read-only root, all
capabilities dropped, `/proc`, `/sys` and `/` mounted read-only, and a Docker socket proxy. For
the new modules it also needs the tap folder read-only and Docker secrets:

```yaml
services:
  helper:
    # ... the existing settings ...
    secrets:
      - qbittorrent-password
      - sonarr-api-key
      - radarr-api-key
      - mediarium-api-key
      - github-token
    volumes:
      # ... the existing mounts ...
      - ${HOME}/.local/state/glance:/tap:ro

secrets:
  qbittorrent-password:
    file: ./secrets/qbittorrent-password
  sonarr-api-key:
    file: ./secrets/sonarr-api-key
  radarr-api-key:
    file: ./secrets/radarr-api-key
  mediarium-api-key:
    file: ./secrets/mediarium-api-key
  github-token:
    file: ./secrets/github-token
```

- Compose mounts each secret at `/run/secrets/<name>`; the `*_file` keys point there.
- With `network_mode: host`, module URLs can stay `127.0.0.1`.
- The image runs as uid 65532: make the secret files readable by it (for example
  `chown 65532` or `chmod 0444`), and the tap folder readable (`chmod 0755` on the folders).
- The tap script runs as the desktop user and writes the JSON; the container only reads it.

## systemd deployment

As an alternative to Docker, install `linux/glance-helper.service` as
`glance-helper.service`:

```ini
[Unit]
Description=Glance helper
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
DynamicUser=yes
StateDirectory=glance-helper
ExecStart=/usr/local/bin/glance-helper run --config /etc/glance-helper/config.toml
Restart=on-failure
RestartSec=5s
LoadCredential=qbittorrent-password:/etc/glance-helper/secrets/qbittorrent-password
LoadCredential=sonarr-api-key:/etc/glance-helper/secrets/sonarr-api-key
LoadCredential=radarr-api-key:/etc/glance-helper/secrets/radarr-api-key
LoadCredential=mediarium-api-key:/etc/glance-helper/secrets/mediarium-api-key
LoadCredential=github-token:/etc/glance-helper/secrets/github-token
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
```

- `DynamicUser` gives the helper a temporary user; `StateDirectory=glance-helper` gives it
  `/var/lib/glance-helper` (set `data_dir` to that instead of `/data`).
- `LoadCredential` files are readable by root only on disk and appear to the service under
  `/run/credentials/glance-helper.service/<name>`; point the `*_file` keys there.
- `ProtectSystem=strict` keeps everything read-only except the state directory and the
  credentials. `ProtectHome=read-only` still lets the helper read the tap file under the user's
  home; move the tap folder or set `tap_file` if the home directory is hidden.
- The Docker socket is not needed by the helper itself, only by the socket proxy; without Docker,
  point `modules.docker.url` at a proxy or leave the section out.

## Window for Linux desktops and the Mac

`desktop/` (`glance-window`) is the helper's window on both systems, the one Windows has
(`shared/helper-ui`), with the pages Phones, Pair a phone, Settings and Log. It is a program of its
own: it asks the running helper through the control socket (`status`, `devices`, `pair`, `revoke`,
`log`, `restart`) and edits `config.toml` without touching what it does not show. `restart` checks
the file first and then replaces the helper's process; a file the helper refuses is put back.

- **Linux.** `linux/appimage.sh` packs the window and the helper into one AppImage. On its first
  start it writes `~/.config/glance-helper/config.toml` and the user service
  `~/.config/systemd/user/glance-helper.service`, and starts it. The data folder is
  `~/.local/share/glance-helper`. Where there is no systemd it runs the helper itself.
- **Mac.** The menu bar app runs the helper and opens the window.
- `enabled = false` in `[modules.system]`, `[modules.media]`, `[modules.claude_usage]` or
  `[modules.codex_usage]` switches the module off and keeps its settings; the switches use it.

`GLANCE_HELPER_PREVIEW=<folder> cargo test -p glance-helper-desktop` writes a picture of every page.

## Mac

The same program runs on a Mac, inside `Glance Helper.app` (`mac/`). Differences:

- Settings are in `~/Library/Application Support/Glance Helper/config.toml`, written on the first
  start, with the data folder beside it. The log is `~/Library/Logs/Glance Helper.log`.
- `system` reads `top`, `vm_stat`, `netstat` and `sysctl`; `[modules.system]` accepts `disks`,
  while `proc`, `sys` and `interface` have no effect. There is no temperature.
- `[modules.media]` shares what Music or Spotify plays (topic `media`, with the usual actions).
  Covers and loudness are not sent. macOS asks once per player for permission to control it.
- Every other section above works as on Linux.

`mac/package.sh` makes the `.dmg`; `linux/package.sh` makes the archives for Linux servers.
