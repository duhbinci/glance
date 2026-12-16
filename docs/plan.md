# Glance: plan

Status: 2026-12-16. Early development. The phases in section 14 are the to-do list.

## 1. Goal

Replace PhoneBox with our own app, **Glance**, for Android and jailbroken iPhones, built on one Rust core. It is the launcher on the POCO C31, talks directly to our helpers over Wi-Fi, signs in to calendars itself, and has every page the PhoneBox setup has today.

Done means:

- The phone starts into Glance, and no PhoneBox process runs anywhere.
- All 11 current pages work, checked against section 4.
- A helper is added by scanning a QR code. No secret is ever copied by hand.
- Calendars come from several signed-in accounts, with no shared ICS links needed.
- New pages can be made on the phone without a rebuild.
- The same code runs on a jailbroken iPhone 6s Plus, within the limits in section 3.
- The app is generic and open source: no personal address, name, place or account is in this repository (section 17).

Devices that must work: **POCO C31** (Android 10 or 11) and a **jailbroken iPhone 6s Plus** (iOS 15). Both are slow by today's standards, so they set the performance budget. Newer phones should work too, but these two decide.

Not in this plan: use outside the home network, Play Store or App Store listing, tablets and several phones at once (the protocol allows more than one phone, but nothing is tuned for it).

## 2. Main decisions

| Topic | Decision | Reason |
|---|---|---|
| Android UI | [Slint](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/general/), gated by a test on the POCO (phase 0) | Keeps Android in Rust, compiled, with no web view |
| iOS and Mac UI | SwiftUI on the same Rust backend, through [UniFFI](https://github.com/mozilla/uniffi-rs) | Apple's own toolkit, and the code can later move into the SpringBoard tweak (phase 11) |
| Windows UI | Win32 from Rust, through the `windows` crate | Small, no extra runtime. The tray menu and a few simple windows need no larger toolkit |
| Linux | Command line only: `glance-helper run`, `pair`, `devices`, `revoke`, `status` | Servers have no screen. A graphical interface is deferred |
| If Slint fails the test | Jetpack Compose on Android, through the same UniFFI layer | Only the Android drawing code is lost |
| System features | Rust core, plus a small Kotlin layer on Android and Swift on iOS | Android delivers permissions, broadcasts and camera frames to Java classes. 100% Rust is not possible there |
| Data path | The app connects to each helper directly | The server being down no longer stops the music controls of another computer |
| Helper | One Rust codebase, two builds: Docker (headless) and tray app | Replaces `feeder-rs` and `relay-rs` |
| Pairing | One-time QR code, then a separate credential per phone | Each phone can be revoked alone |
| Calendar | Accounts on the phone, plus direct Microsoft and iCloud sign-in | Covers several accounts per provider with the least OAuth work (section 8) |
| Claude usage | Collected by helpers, several accounts; **no Claude login in the app** | Anthropic does not allow that login (section 3) |
| Custom pages | Pages are data, drawn by native widgets, edited in the app | No rebuild, and no downloaded code to run |
| Repository | New, one folder per platform and a `shared/` Rust backend | Starts with a clean history. The old PhoneBox setup stays in its own private repository, and its collectors are ported from there |
| Licence | MIT (planned) | Simple, matches the PhoneBox code we reuse, and works with Slint's royalty-free licence |

**The price of two UIs:** each built-in page is drawn twice, once in Slint and once in SwiftUI. To keep that small, everything except drawing lives in Rust (section 5). Slint draws its own controls instead of Android's, which suits a wall display with its own look.

## 3. Limits that change the request

1. **Claude login inside the app is not allowed.** Anthropic's [legal page](https://code.claude.com/docs/en/legal-and-compliance) says it "does not permit third-party developers to offer Claude.ai login into their own applications". We keep today's method (the Claude Code status line reports usage to the helper) and extend it to several accounts per computer. See section 10.
2. **iOS cannot replace the launcher**, list installed apps, or start arbitrary ones. On iPhone, Glance is a full-screen app. Guided Access can keep it in front. It can open other apps only through their URL schemes. This holds for the app. A later SpringBoard tweak is meant to lift it (phase 11).
3. **Google sign-in has no simple cross-platform route.** Google [no longer supports](https://developers.google.com/identity/protocols/oauth2/native-app) custom URI redirects on Android and has deprecated loopback redirects for mobile clients. Its [device-code flow](https://developers.google.com/identity/protocols/oauth2/limited-input-device) has no calendar scope. Reading the phone's own Google accounts avoids all of this.
4. **A work Outlook account may need approval** from the company's administrator, whatever we build. Test this early with the real account.
5. **iOS means a jailbroken iPhone.** That is the only supported way to install Glance on iOS, and every public document says so. Installing on a jailbroken phone should avoid Apple's 7-day signing limit; phase 0 confirms it and picks the method. Building still needs a Mac and Xcode.
   - A jailbreak that has to be started again from a computer after each reboot also affects Glance: until then the app may not open. The documents must mention it.
   - The 6s Plus stops at iOS 15, and iOS 15 is reported as the [oldest version Xcode 26 and 27 can target](https://developer.apple.com/forums/thread/838591). A later Xcode may drop it, so the Xcode version is pinned.
   - Newer system calls need an iOS 15 alternative, for example the calendar permission request, which changed in iOS 17.
6. **The POCO may run 32-bit Android.** Some phones with this class of chip do, and then we need `armv7-linux-androideabi` instead of `aarch64-linux-android`. This is unverified, as no phone was attached while planning. It is the first check of phase 0.

## 4. What must carry over

| Page today | Data today | Source in Glance |
|---|---|---|
| Home: clock, Nepali digits, Bikram Sambat date, sky, weather, next meeting | `wx`, `npDate`, `cal` | App: Open-Meteo, `nepdate`, calendar accounts |
| World clock: compass dial, city scenes, weather per city | `wx`, `places.json`, `worldCity` | App: places saved on the phone |
| Calendar: current or next event, agenda | `cal` | App: calendar accounts |
| Focus: Pomodoro, today's events | page state, `cal` | App. The timer now survives a restart, which PhoneBox prevented |
| Music: track, cover, progress, buttons, volume | `nowPlaying`, `nowPlayingCover`, PhoneBox media | Helper on the computer that plays |
| Claude: 5-hour and weekly use per computer | `claudeUsage` | Helpers, per account |
| Server: CPU, memory, disk, temperature, network, containers, qBittorrent, Sonarr, Radarr | `server` | Docker helper |
| System: CPU, GPU, memory, video memory, disks, network of the PC | PhoneBox `state.pc` | **New collector** in the tray helper |
| Sessions: AI sessions, GitHub reviews and pull requests | PhoneBox `work` | **New collector** (section 10) |
| Ship: merged pull requests, deploys, failed runs | `ship` | Docker helper |
| Shortcuts: run actions on the PC, open phone apps | PhoneBox shortcuts | Helper actions and the app launcher |

System, Sessions and Shortcuts depend on PhoneBox's own agent, so there is no code in this repository to move. They are new work.

Screen rules: full screen, notch respected, no text on art, readable at 3 m, one line per field with scrolling, minimal motion.

## 5. Architecture

```mermaid
flowchart LR
  subgraph Phone
    UI[Slint pages on Android, SwiftUI on iOS]
    Core[Rust backend: state, accounts, sync]
    Plat[System features of Android or iOS]
    UI --- Core --- Plat
  end
  Server[Docker helper on a server]
  PC[Tray helper on a Windows PC]
  Mac[Tray helper on a Mac]
  Net[Open-Meteo, Microsoft, iCloud]
  Core <-->|pinned TLS WebSocket| Server
  Core <-->|pinned TLS WebSocket| PC
  Core <-->|pinned TLS WebSocket| Mac
  Core --> Net
```

### Repository layout

One folder per platform, plus `shared/` for everything that is not tied to one:

```
shared/              Rust only, no interface
  protocol/          messages and pairing between app and helper
  core/              app backend: storage, sync, page models, custom pages
  calendar/          accounts, sign-in and the calendar providers
  weather/           Open-Meteo, places, sun, moon and sky
  helper/            helper backend: server, pairing, modules, actions
  ffi/               UniFFI layer that gives Swift and Kotlin the backend
  design/            colour, size and spacing tokens, fonts, scenes
android/             the app and launcher: Slint interface, Kotlin layer, Gradle project
ios/                 the app: SwiftUI interface, later the SpringBoard tweak
mac/                 menu bar helper: SwiftUI interface, media control
windows/             tray helper: Win32 interface in Rust, media control, installer
linux/               command-line helper and its Docker image, and the app in a 1600x720 window for development
```

- **The backend is Rust.** Every network call, sign-in, token refresh, cache and rule lives in `shared/`. Platform folders never call a web service themselves.
- **Each platform has its own interface** and does not share interface code with the others. It may only draw, take input and use system features.
- A platform folder may depend on `shared/`, never on another platform folder, and `shared/` never depends on a platform folder.
- System features such as the camera, secret storage or player control are traits in `shared/`, implemented in the platform folder.
- CI builds only the platforms a change touches. A change in `shared/` builds all of them.

### Page models

The core turns raw data into a finished model for each page: texts already formatted, colours and states chosen, progress as a number, art as an image. Slint and SwiftUI only place and animate it.

- A rule such as "a meeting that has started shows *ends in*" exists once, in Rust, with one test.
- Scenes are rendered to images in Rust, so both systems show the same art.
- Sizes, colours and spacing come from one token file that generates both Slint and Swift code.
- SwiftUI is limited to what iOS 15 has.

### Platform traits

Each is small and has a desktop fake, so most of the app can be developed and tested without a phone.

| Trait | Android | iOS |
|---|---|---|
| `SecretStore` | Keystore key that encrypts a local file | Keychain |
| `Location` | `LocationManager`, coarse | CoreLocation |
| `QrScanner` | CameraX frames, decoded in Rust | AVFoundation's own QR reader |
| `DeviceCalendars` | `CalendarContract` | EventKit |
| `Launcher` | installed apps, icons, start app | not available |
| `WebSignIn` | Custom Tabs | `ASWebAuthenticationSession` |
| `Display` | keep awake, immersive mode, brightness | keep awake, brightness |

### Ready for a SpringBoard tweak

On iOS, Glance starts as an app and is later meant to become a jailbreak tweak that changes SpringBoard, the iOS home screen. Three rules keep that possible without a rewrite:

- The `shared/` crates are plain libraries. They do not own the process, the main loop or the app lifecycle: whoever hosts them starts them, stops them and passes them a data folder.
- Only the code in `ios/` knows that it runs inside an app. A tweak is one more host beside it.
- Nothing that can crash or use much memory is designed to run inside SpringBoard, because a crash there takes down the whole home screen.

### State and storage

- One store holds the latest value of every feed with its time and lifetime. Pages subscribe to it.
- Every value is `fresh`, `stale` or `missing`, and pages show which. A dead helper must never look like live data.
- SQLite holds settings, places, pages, cached events and the last forecast, so the app starts with content while offline.
- Secrets never go into SQLite, only into `SecretStore`.

## 6. Helpers

### Modules

A helper announces which modules it has, and the app offers only those pages and widgets.

| Module | Docker | Tray (Windows, macOS) | Origin |
|---|---|---|---|
| `system` | yes | yes | `stats.rs`; GPU support is new |
| `docker` | yes, through the read-only socket proxy | no | `stats.rs` |
| `downloads` (qBittorrent) | yes | no | `stats.rs` |
| `media-library` (Sonarr, Radarr) | yes | no | `stats.rs` |
| `github` | yes | no | `sources.rs`; review requests are new |
| `media` (player control) | no | yes | `relay-rs/media` |
| `claude-usage` | yes | yes | `claude.rs`, `usage.rs` |
| `ai-sessions` | yes | yes | new |
| `actions` (shortcuts) | optional | yes | new |

Monitoring another server means running the Docker helper there and scanning its code. The Server page gets a server picker, and alerts (disk nearly full, container down, helper unreachable) appear on Home.

### Configuration

- One documented file per helper: its name, modules and their addresses. Nothing is assumed about the network.
- The old code has fixed host names, addresses and a repository name. None of that is carried over: a helper has a generated id and a name chosen by its owner.
- Secrets come from environment variables or files. Any secret manager can fill them.

### Docker build

- Keeps today's hardening: read-only mounts, socket proxy, Compose secrets.
- Uses host networking, as now, for correct network figures and discovery.
- The image is built for `amd64` and `arm64`, and published to GHCR once the project is public.

### Tray build

- Keeps the tray menu, start at login, installers and self-update from `relay-rs`.
- Adds *Pair a phone*, *Paired phones* and *Actions*.
- **It now accepts connections**, where the relay only made outgoing ones. Windows will ask once for firewall permission, which needs an administrator.

### Actions

The helper owns a list of named actions, such as *Lock* or *Open VS Code*. The phone sends only the action's id. It can never send a command line, path or argument. Actions are added on the computer, not from the phone.

## 7. Pairing and protocol

### Pairing by QR code

1. On a tray helper, choose *Pair a phone*. It opens a page on `127.0.0.1`, reachable only from that computer.
2. On a server, run `docker compose exec helper glance-helper pair`, which prints the QR code in the terminal. A web page is optional and needs an admin password, because anyone who can see a pairing page can pair.
3. The code holds the helper's id and name, its addresses, its certificate fingerprint and a one-time secret. It works once and expires after 2 minutes.
4. The app scans it, connects, and accepts only a certificate with that fingerprint.
5. The helper creates a 256-bit credential for this phone. The app keeps it in `SecretStore`; the helper keeps only its hash.
6. The helper shows the phone's name and the permissions given: *view*, *media*, *actions*.

A phone fixed to the wall may not be able to point its camera at a screen, so there is also a typed route: address plus a short code. Short codes need strict limits: 5 tries, then the code is void.

### Connection

- One WebSocket per helper over TLS, with the pinned certificate. A changed certificate stops the connection with a clear message and a *Pair again* button.
- Reconnects back off from 1 s to 30 s, and retry at once when Wi-Fi returns.
- Helpers are also announced by mDNS, so a changed IP address is found by helper id. The fingerprint is still checked.

### Messages

| Direction | Message | Content |
|---|---|---|
| App to helper | `hello` | protocol version, credential, wanted topics |
| Helper to app | `welcome` | helper version, modules, permissions |
| Helper to app | `update` | topic, value, time, lifetime |
| App to helper | `command` | id, module, action id |
| Helper to app | `result` | command id, success or a readable error |
| App to helper | `fetch` | large items such as cover art, by hash |

- Messages are JSON, which is easy to inspect; the volume is small. Cover art travels as binary frames, so PhoneBox's 64 KB limit disappears.
- Helpers send only subscribed topics, so GPU figures are not collected while no page shows them.
- Commands expire after 5 s, as today, so a delayed *Next* does not skip a track later.
- The version is agreed in `hello`. A helper supports the current and the previous protocol version.

## 8. Calendars

All providers implement one trait and produce one event type: account, calendar, title, start, end, all-day, location, meeting link, status.

| Provider | Route | Several accounts |
|---|---|---|
| Google | Accounts on the phone, read through the system calendar. *Add Google account* in Glance opens Android's own add-account screen | yes |
| Outlook.com and Microsoft 365 | Direct sign-in in the browser (PKCE), then Microsoft Graph with read-only calendar access | yes |
| iCloud on Android | CalDAV with an [app-specific password](https://support.apple.com/en-us/102654) | yes |
| iCloud and the rest on iOS | EventKit, which already includes every account set up on the iPhone | yes |
| Nextcloud, Fastmail and similar | The same CalDAV code | yes |
| ICS link | Kept as a fallback, for example when a company blocks Graph. The parser exists in `calendar.rs` | yes |

Direct Google API access is left out on purpose. On Android it would use the same phone accounts, plus a Google Cloud project to maintain. Add it only if measured sync delay through the system calendar is too long.

Details that need care:

- The same meeting in two accounts is shown once, matched by iCalendar UID and start time.
- Each calendar can be hidden, coloured, or left out of Home's *next meeting*.
- Recurring events: system calendars and Graph's calendar view return expanded events. CalDAV and ICS need our own expansion, which today covers daily and weekly rules only and must gain monthly and yearly.
- Declined meetings are hidden and cancelled ones removed.
- An expired sign-in shows *Sign in again* on that account and keeps the others working.
- The Microsoft app id ships with the app, since it is not a secret for this kind of sign-in, and can be replaced in settings by people whose company requires its own.
- A company can refuse access to a work account. Phase 0 tests one, and the ICS link is the fallback.
- Access is read-only. Tapping a meeting link opens it on the phone, or on the Mac through a helper action.

## 9. Weather, places and location

- The app calls Open-Meteo itself, one request for all places, at most every 30 minutes. The code, caching and mood rules come from `weather.rs`.
- wttr.in stays as the fallback. WeatherAPI is dropped, because its key would have to be on the phone.
- Places are managed in the app: search by name (Open-Meteo geocoding), reorder, delete, set Home. A new install starts with no places and asks for Home. Places can be imported and exported as a file.
- Home can be *fixed* or *current location*. The app asks for approximate location only, and rounds it to one decimal (about 11 km) before any request, as now.
- Location is read on start, after a reconnect and every 30 minutes, not continuously. If permission is refused, Home stays at its saved place.

## 10. Claude usage and AI sessions

**Usage, several accounts**

- `claude-usage-tap` keeps reading only the percentages and reset times that Claude Code gives its status line. No credential is read.
- It writes one file per Claude profile instead of one per computer. Claude Code profiles are separated by `CLAUDE_CONFIG_DIR`.
- Each profile gets a label in the helper, for example *Personal* or *Work*.
- The same account on two computers is merged, and the newest report wins.
- Limit: figures refresh only while Claude Code is used on that computer. The page shows their age, as it does now.

**Sessions**

- Claude Code hooks report start, busy, waiting and stop to the local helper. The helper forwards the tool, project name and state, never prompts or output.
- Other tools can be added later behind the same message.
- GitHub reviews and own pull requests come from the `github` module, using a token given to the helper.

## 11. Launcher on Android

- Glance declares itself as a home app, so Android offers it when Home is pressed.
- App drawer: search, favourites, icons, hide apps, open app info, uninstall.
- Keeps the screen awake on power, hides the system bars and starts after a reboot.
- Optional, off by default: notification badges, which need notification access.
- **Recovery:** three crashes within a minute start a plain safe screen with the app list, settings and *Use the old launcher*. The stock launcher stays installed. Without this, a bad update could lock us out of the phone.
- To test on the POCO: whether MIUI keeps Glance as default, whether gesture navigation works with another launcher, and whether its battery saver stops the app.

## 12. Pages and the page editor

**Built-in pages** are compiled in: Slint on Android, SwiftUI on iOS. The 11 pages above are of this kind.

**Custom pages** are data, so one page works on both systems. Each system has its own set of widgets to draw it:

```toml
name = "Rack"
grid = { columns = 12, rows = 6 }

[[widget]]
type = "gauge"
at = [0, 0, 4, 3]
label = "CPU"
value = "legion/system.cpu"
unit = "%"
warn_above = 85
```

- First widgets: value, gauge, progress bar, sparkline, list, clock, weather, next event, media controls, action button, app button, image, text.
- The editor runs on the phone: add a page, pick a widget, pick a value from what the paired helpers offer, then drag and resize on the grid.
- A helper can send any JSON value from a `custom` module, so a new data source needs no app update.
- Pages can be exported, imported and edited as text on a computer.
- The editor enforces the minimum text size and the safe area, so custom pages follow the screen rules too.
- A page with an unknown widget or missing value shows a placeholder in that cell and still opens.

Loading raw `.slint` files on the phone is technically possible with `slint-interpreter`, but it is not planned. Slint's royalty-free licence excludes apps that expose its APIs, and data pages cover the need. That licence also requires an *About Slint* notice in the app.

**Art.** The scenes are SVG built by `shared.js` and the page scripts. The drawing functions move to Rust and still produce SVG, which is rendered once per theme and size and then kept as an image. That preserves the look, keeps idle drawing near zero, and lets us compare old and new output directly.

## 13. Security

| Risk | Answer |
|---|---|
| Someone on the Wi-Fi reads or changes traffic | TLS with a pinned certificate from the QR code |
| Someone photographs the QR code | Works once, 2 minutes, and the helper shows every new phone |
| The phone is stolen | Credentials sit behind Keystore; revoke the phone on each helper and sign out of the accounts |
| A paired phone is misused | Per-phone permissions, and actions limited to the helper's list |
| A helper is compromised | It holds no calendar sign-ins and only its own module secrets |
| A fake update is served | Update files are signed, and the public key is built into the app and the helpers |
| Secrets leak into logs | Secret types that cannot be printed, plus a test that searches the logs |

## 14. Phases

Each phase ends with something usable and a check that must pass. PhoneBox keeps running until phase 8.

### Phase 0: prove the risky parts

Throwaway code on the real POCO C31.

- [ ] Read the phone's Android version and supported ABIs.
- [ ] Install the JDK, Android SDK and NDK on the development machine (none are present today).
- [ ] Slint app with one heavy page: World clock with a city scene, the dial drag and scrolling text.
- [ ] Nepali text renders correctly, including joined characters.
- [ ] Works as the home app under MIUI, through a reboot.
- [ ] Kotlin bridge: one permission request and one camera frame decoded in Rust.
- [ ] A SwiftUI version of the page runs on the iPhone 6s Plus, built for iOS 15, with its data coming from Rust through UniFFI.
- [ ] Install the unsigned `.ipa` on the jailbroken 6s Plus, choose the supported method, and check that it still opens after 7 days and after a reboot.
- [ ] Work Outlook account: is consent for calendar reading granted?

**Gate, on both phones:** the dial follows the finger without visible stutter (95% of frames under 20 ms), idle CPU stays under 3%, memory stays under 250 MB, and it runs for 24 hours without a crash. If Slint fails, use Compose on Android over the same core.

### Phase 1: workspace and protocol

- [ ] Workspace, `shared/protocol`, CI for Linux, Windows, macOS and Android.
- [ ] `shared/helper`: TLS server, certificate creation, pairing, credentials, topics, commands.
- [ ] Move `system`, `docker`, `downloads`, `media-library` and `github` from `feeder-rs` with their tests.
- [ ] Docker build on its own port beside the current helper.

**Gate:** a command-line test client pairs with the Docker helper and shows live figures. Wrong fingerprint, reused code and revoked phone are all refused, each with a test.

### Phase 2: app shell and launcher

- [ ] Page swiping, theme tokens, type scale, safe area, scrolling text, icons.
- [ ] Storage, secret store, settings, helper list, QR scanning and typed pairing.
- [ ] Home app, app drawer, safe screen.
- [ ] Desktop development build with recorded data.
- [ ] First-run setup: Home, add a helper, choose pages.

From here on, the core and the UniFFI layer are also built for iOS in every phase, and a plain SwiftUI screen on the 6s Plus shows each new page model. The finished iOS pages follow in phase 9.

**Gate:** pair with a helper by QR on the phone, reboot, and it reconnects by itself. A forced crash loop reaches the safe screen.

### Phase 3: Home, World clock, Server

- [ ] Weather, places, location, sun and moon, Bikram Sambat date.
- [ ] Art moved to Rust. Cities without their own scene get a generic skyline.
- [ ] Nepali digits, the Bikram Sambat date and the clock format become options.
- [ ] Server page with several servers, and alerts.

**Gate:** side-by-side screenshots against PhoneBox are approved. With Wi-Fi off, the pages show old data marked as old.

### Phase 4: tray helper and Music

- [ ] Windows tray helper (Win32, Rust) and Mac menu bar helper (SwiftUI over UniFFI) on the shared backend, with media control.
- [ ] Music page, System page with GPU figures, Shortcuts with actions.
- [ ] Installers and self-update.

**Gate:** play, pause, next and volume work on Windows and macOS in under 300 ms, while the server's helper is switched off.

### Phase 5: calendars

- [ ] Phone accounts, Microsoft sign-in, CalDAV, ICS.
- [ ] Account screen, calendar selection, merging of duplicates.
- [ ] Calendar page, next meeting on Home, Focus page.

**Gate:** two Google accounts, one Microsoft and one iCloud account run together for a week, and match the providers' own calendars, including moved and cancelled recurring meetings.

### Phase 6: Claude, Sessions, Ship

- [ ] Usage per profile, session hooks, GitHub reviews, the three pages.

**Gate:** two Claude profiles on one computer show separate figures.

### Phase 7: custom pages

- [ ] Page format, widgets, editor, import and export, `custom` module.

**Gate:** rebuild a simple version of the Server page in the editor, on the phone, without touching code.

### Phase 8: switch over

- [ ] Glance becomes the default launcher for a week, with PhoneBox still installed.
- [ ] Go through section 4 page by page on the phone.
- [ ] Retire the old PhoneBox setup. It lives in its own repository, so nothing here changes.

**Rollback:** until the removal step, choose PhoneBox again on the phone. Its containers are untouched.

### Phase 9: iOS

- [ ] The 11 pages, settings, pairing and the custom page widgets in SwiftUI.
- [ ] iOS platform layer: Keychain, location, camera, EventKit, sign-in.
- [ ] Portrait layout, background and return behaviour, local-network permission.
- [ ] Installing and updating on a jailbroken iPhone with the method chosen in phase 0, with a guide.

**Gate:** pairing, Home, Music and Calendar work for a week on the iPhone 6s Plus.

### Phase 10: public release

- [ ] Everything in section 17.

**Gate:** someone with no access to our network installs the app and one helper from the public instructions alone.

### Phase 11: SpringBoard tweak (after the app works)

Turns Glance into the home screen on a jailbroken iPhone. Not designed in detail yet. Starting point:

- [ ] Choose the split. Preferred: a small tweak inside SpringBoard that shows Glance and passes on app launches, while Glance itself keeps running as a separate process. Drawing everything inside SpringBoard is the alternative.
- [ ] Support rootless and rootful jailbreaks, whose file locations differ, or choose one.
- [ ] Installed apps, their icons and starting them, behind the same `Launcher` trait as Android.
- [ ] Honeycomb launcher in SwiftUI, like the Apple Watch home screen: round icons in a hexagon grid, larger in the middle and smaller towards the edge, moved by dragging in any direction. The layout maths lives in Rust, so Android can offer the same view. Earlier tweaks to study for behaviour, not code: [Bridge](https://www.idownloadblog.com/?p=1005329) (iOS 14 to 16, also rootless) and [Honey](https://www.idownloadblog.com/?p=739738) (iOS 11 and 12).
- [ ] Test early that SwiftUI views work inside SpringBoard on the 6s Plus. [Orion](https://github.com/theos/orion) allows tweaks in Swift and supports rootless jailbreaks, but no source confirms this exact combination.
- [ ] Off switch and recovery: if SpringBoard crashes after Glance loads, the next start leaves Glance off.
- [ ] Package as `.deb` for jailbreak package managers, added to every release. This also gives iOS normal in-place updates.

**Gate:** the 6s Plus uses Glance as its home screen for a week, and a forced crash brings back the normal home screen without a computer.

## 15. Testing and releases

- **Core and protocol:** unit tests, recorded responses for each provider, and property tests for recurring events and time zones.
- **Helper and app together:** a real helper in CI, covering disconnects, slow replies, expired pairing and older protocol versions.
- **Screens:** each page rendered at 1600x720 in fixed states (normal, empty, stale, very long text, night) and compared with stored images.
- **On the phone:** `adb` screenshots before any layout is called done, as a rule.

### Artifacts

Every release is built from a version tag by CI and publishes everything together, or nothing if one build fails:

| File | For |
|---|---|
| `.apk` | Android, one per ABI that phase 0 shows is needed |
| `.ipa` | Jailbroken iPhones only, unsigned. The release notes say so next to the file |
| `.exe` | Tray helper for Windows, installed per user |
| `.dmg` | Tray helper for macOS, Apple silicon and Intel |
| Docker image, `amd64` and `arm64` | Server helper, on GHCR |
| `manifest.json`, signatures, `SHA256SUMS` | What the updaters read and check |

- The app and the helpers share one version number and one release. They still accept the previous protocol version, because phones and helpers never update at the same moment.
- The iOS build needs a macOS runner with the pinned Xcode.

### Incremental updates

Two requirements. The first is never optional; the second saves download size.

1. **Update in place.** A new version installs over the old one and keeps settings, accounts, pages and paired helpers. Nobody uninstalls or pairs again.
   - The Android signing key, the app ids and the installer ids never change. The signing key has an offline backup, because losing it would force a reinstall.
   - Database and settings changes run as numbered migrations, in one transaction, after a backup. A failed migration restores the backup.
   - Skipping versions works. CI installs older releases, fills them with data and updates them to the new build.
   - If a tray helper does not start after an update, the previous version comes back.
2. **Download only what changed**, where the system allows it.

| Target | How |
|---|---|
| Android | A patch from the installed APK to the new one. The app rebuilds the full APK, checks its hash and signature, and Android asks for confirmation |
| Tray helpers | A patch from the installed version, checked the same way |
| Docker | Image layers: dependencies and the binary sit in separate layers |
| iOS (jailbroken) | The whole `.ipa`, installed over the old version. Patches only if the method chosen in phase 0 allows them |

- CI makes patches from the last three releases. From an older version, or if a patch fails its check, the updater downloads the full file.
- A patch is never trusted by itself. Only the finished file's signature counts.
- Phase 4 ships updates with full files first. Patches follow once their real size is measured, and stay only if they save enough to be worth it.
- While this repository is private, a helper with a read token can hand out the files on the local network. After it becomes public, they come from GitHub Releases. Only the address changes.

- **Commits:** small, one change each.

## 16. Risks

| Risk | Likelihood | Response |
|---|---|---|
| The UI is too slow on the POCO or the 6s Plus | medium | Phase 0 decides before real work starts |
| MIUI interferes with another launcher | medium | Tested in phase 0; fall back to a full-screen app that starts at boot |
| The two UIs drift apart | medium | Logic stays in page models, shared tokens, and the same test data rendered on both |
| A later Xcode drops iOS 15 | medium | Pinned Xcode; the 6s Plus then stays on the last build it supports |
| Company blocks calendar access | medium | ICS link for that account |
| CalDAV details differ between servers | medium | Test against iCloud and one other server |
| Moving the art takes longer than expected | medium | Start with Home and two cities; other cities use a generic skyline |
| PhoneBox-only pages are underspecified | low | Sessions and System have clear payloads in the current page scripts |

## 17. Keeping the repository publishable

The repository is private during development and becomes public when the app is finished. Its whole history becomes public with it, so it has to be clean from the first commit.

- No personal value in code, tests, examples, documents or commit messages: no real addresses, host names, places, accounts or email addresses. Examples use `192.0.2.x` and `helper.example`.
- Commits use a GitHub no-reply address.
- CI runs a secret scan on every push.
- Personal configuration lives outside this repository.

Before switching to public:

- [ ] Scan the full history again for secrets and personal values.
- [ ] Read through old workflow logs and releases, which become public too.
- [ ] Licence file, the MIT notice for the media code taken from PhoneBox, and *About Slint* in the app.
- [ ] The README, release notes and install guide state that iOS needs a jailbroken device.
- [ ] Public documents: install, pair, modules, custom pages, building, contributing, reporting a security problem.
- [ ] Workflows from outside pull requests run without access to signing keys.

## 18. Decisions

Made on 2026-12-16:

1. Claude usage comes through the helpers. There is no Claude login in the app.
2. The project is a generic open-source app and becomes public once finished.
3. It must run at least on a jailbroken iPhone 6s Plus and the POCO C31. On iOS, only jailbroken devices are supported.
   The iOS app is the first step towards a SpringBoard tweak with a honeycomb launcher.
4. Work calendars depend on the company's approval, tested in phase 0.
5. No F-Droid. Android users install the signed APK from GitHub Releases.
6. The apps and helpers live in this repository, apart from the old PhoneBox setup.
7. Every release publishes all installers, and updates install over the previous version.
8. The iOS interface is SwiftUI. Android stays in Slint, and both share the Rust core.
9. One folder per platform (`mac/`, `ios/`, `android/`, `windows/`, `linux/`) and a Rust backend in `shared/`. All service calls are in the backend, and each platform has its own interface: SwiftUI on iPhone and Mac, Win32 in Rust on Windows, Slint on Android, and a command line on Linux. A Linux interface is deferred.
