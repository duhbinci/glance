# TODO

Each epic from [MILESTONES.md](MILESTONES.md) is broken into stories, and each story into subtasks.

- A subtask is ticked as soon as it is done.
- A story is closed when all of its subtasks are ticked.
- `(phone)` marks a subtask that only counts as done once it has been checked on the POCO C31.

---

## GL-1: Apple TV page redesign

- **GL-1.1 Approved pages: Home, World, Focus, Claude**
  - [x] Frosted GlassCard, TvHero and TvStatCard components in `android/ui/tv.slint`
  - [x] Inter font everywhere except Nepali text
  - [x] Approved by the user
- **GL-1.2 Sessions and Ship**
  - [x] Empty state: one hero message, no duplicate text, no empty cards
  - [x] Filled state checked with sample GitHub data
- **GL-1.3 System**
  - [x] Empty state reads "Not connected", with no dash cards
  - [x] Filled layout: CPU as the hero, plus GPU, Memory, Disk and Network cards
  - [ ] Filled state checked with real helper data (phone)
- **GL-1.4 Calendar and Shortcuts**
  - [x] Two wide event cards, no cut-off text, no raw meeting links
  - [x] Shortcuts as 2 rows of 6 with room for the art
  - [x] Show the place as "Online" or "Google Meet" when it is a link (Rust/Kotlin side)
- **GL-1.5 Music**
  - [x] Transport card: white play button, plain previous/next icons, frosted card
  - [x] Title wraps and never cuts mid-word; the moon or sun stays clear of the text
  - [x] Album cover slot (`music-cover`)
  - [x] Album cover as the record's label; long titles stop at two lines, clear of the buttons
  - [x] Progress runs along the real Annapurna skyline seen from Pokhara (`scripts/annapurna_skyline.py`)
  - [x] Layout bugs from the phone check: scrolling text direction, cut third list row, Server page overlaps, About text
  - [x] Checked on the phone: Music, World, list rows; not yet: Server page, Settings switches and page lists
  - [x] Time left on the left (`-03:33`, hours for long videos), "Ends at 02:39 PM" on the right, cover turns once per song, soft moving light on the ridge
  - [x] Pages after a hidden page no longer turn blank; World buttons clear of the dial and text
  - [x] Song shapes the mountains: helper topic `media.levels` (loudness only) and the phone drawing
  - [x] New Windows helper installed (old one kept as `glance-helper.old.exe`); song mountains seen on the phone
  - [ ] Claude and Codex usage seen on the phone (Claude needs `scripts/claude-usage-tap.sh` in the status line)
  - [x] Redesigned: the cover is a record rising behind the Himalaya, the ridge is the progress bar, the sky takes the cover's colours, all controls sit together
  - [x] One mountain per song: the shape is fixed after the first 3 seconds and progress is traced along it
  - [ ] Fixed mountain seen on the phone
  - [ ] Faint back/home/menu shapes reported on this page only; the app draws none, cause not found
  - [ ] Redesign checked on the phone (phone)
  - [ ] Checked with a real track from the PC helper (phone)
- **GL-1.6 Phone check**
  - [ ] Swipe through every page in all four phases on the phone (phone)

## GL-2: Page artwork

- **GL-2.1 Pipeline**
  - [x] `scripts/make_phases.py`: day plus graded dawn, dusk and night
  - [x] `scripts/lift_horizon.py`: move the subject above the card row
  - [x] `scripts/make_blur.py`: blurred copies for the frosted cards
- **GL-2.2 Home:** [x] New art: Phewa Lake, Machhapuchhre and Tal Barahi, drawn by `scripts/home_scene.py` so nothing sits under the clock · [x] The old pagoda and stupa art stays on Calendar, so pages 1 and 2 differ
- **GL-2.3 Focus:** [x] Machhapuchhre and sailboat art (agy) installed
- **GL-2.4 Claude / AI Usages:** [x] Corrected Boudhanath stupa installed · [ ] Checked on the phone (phone)
- **GL-2.5 Sessions:** [x] Page removed; running sessions show on AI Usages, GitHub reviews on Ship · the hillside house art is unused now
- **GL-2.8 City art:** [x] Kathmandu redrawn and Paris added (`scripts/city_scenes.py`) · [x] Copenhagen, Hong Kong, Sydney, Bangkok, Madrid, Coral Gables and Fairfax (`scripts/city_landmarks.py`) · [x] New York and Tokyo drawn · [ ] both seen on the phone
- **GL-2.10 System and Shortcuts art:** [x] Khumbu gorge and Mustang caravan drawn in four phases (`scripts/himal_scenes.py`) · [ ] seen on the phone
- **GL-2.9 Clock font:** [x] Inter cut as "Glance Clock" with a clear 1 and a colon centred on the digits (`scripts/clock_font.py`; it was Outfit) · [x] seen on the phone
- **GL-2.6 Ship:** [x] Gemini image 2 (pagoda house on a curved terraced hill) installed, all four phases plus blurs · [ ] Checked on the phone (phone)
- **GL-2.7 Remaining pages:** [ ] System · [ ] Shortcuts · [x] Music (drawn in the app, no picture files)

## GL-3: Idle fade (removed)

The user asked for it to be removed on 2026-12-19.

- [x] Built: 30 s fade to the art, first tap only wakes
- [x] Remove the timer, the overlay, the user-activity wiring and the preview hook (taps go straight to controls)
- [ ] Checked on the phone (phone)

## GL-16: Home page tidy-up

- [x] Remove the "Today", "Bikram Sambat" and "Weather" labels from the Home cards (card content is centred when there is no label)
- [x] English (Gregorian) dates always in Latin digits, with an "AD" suffix (Home: `DECEMBER 2026 AD`, World: `16 December 2026 AD`)
- [x] Bikram Sambat dates always in Devanagari digits (`पुष २०८३`)
- [x] Time and temperature digits (clock, World big time, dial readouts, Home weather) follow the Latin / Nepali setting
- [ ] Checked on the phone (phone)

## GL-4: Clock and world correctness

- [x] Time zone detection turned on (`jiff` `tz-system`), so the phone shows Kathmandu time instead of UTC
- [x] A place in Home's time zone shows once, labelled "Home"
- [x] World page text uses Mukta, so Nepali digits render (they showed "NO GLYPH")
- [x] Home shows its time zone's city instead of "Home" (`Asia/Kathmandu` reads "Kathmandu", `KTM`), including "ahead of / behind Kathmandu"
- [x] Home gets its city art even when the city is not a saved place (it fell back to the generic skyline)
- [x] Own art for the ten drawn cities; any other city shares one skyline in different colours
- [x] Landscape: more room between the city, the time and the + and reload buttons
- [x] The buttons no longer touch the text above (seen on the phone in landscape with weather showing)
- [ ] World page: the refresh button overlaps a dial label in portrait; "Add city" is hard to read over dark art in landscape
- [ ] All checked on the phone (phone)

## GL-5: Calendar accounts screen

- [x] Settings-style layout: Done button, Accounts, Calendars with Show and Home switches, Other accounts
- [x] Redirect URL and client ID moved behind "Advanced"
- [ ] Checked on the phone with a real Google account and its calendars (phone)

## GL-6: Windows helper: data

- **GL-6.1 Modules**
  - [x] `media`: GSMTC session, endpoint volume and mute, actions, cover art
  - [x] `system`: CPU, RAM, disks, network, GPU through nvidia-smi
- **GL-6.2 Transport**
  - [x] Loopback-only listener; adb reverse added every 5 s and removed on exit
  - [x] No adb started while Windows shuts down (its error box held up the shutdown)
  - [ ] Shutdown with the new helper installed shows no adb error (user)
  - [x] No mDNS announcement; the reverse is put back when it disappears
- **GL-6.3 Phone side**
  - [x] Music page and buttons wired to the helper
  - [x] GPU and VRAM tiles
  - [x] Saved loopback address is never dropped
- **GL-6.4 Code review fixes:** [x] All findings fixed
- **GL-6.5 End-to-end:** [ ] Run the helper, pair over USB, check Music and System (phone)

## GL-7: Windows helper: tray app

The plan is in [docs/phonebox-port-plan.md](docs/phonebox-port-plan.md).

- [x] Plan written
- **GL-7.1 WP-D1 Runtime refactor:** [x] `runtime.rs` (command and event enums, [docs/windows-runtime-api.md](docs/windows-runtime-api.md)) · [x] DPAPI `secrets.rs` · [x] `autostart.rs` · [x] `logbuf.rs` · [x] 32 tests pass
- **GL-7.2 WP-D2 Tray UI:** [x] Tray icon and menu · [x] Single instance · [x] Devices tab · [x] Pair tab (QR) · [x] Send secret tab · [x] Settings tab · [x] Logs tab · [x] Manifest, DPI and dark title bar
- **GL-7.3 Cleanup:** [x] Remove the CLI · [x] Update docs/windows-helper.md

## GL-8: Encrypted secret transfer

- [x] Protocol: `provision` / `provision_result` messages, 8 KB limit, old phones ignore it
- [x] `provision` grant stored per phone (off for existing pairings), granted with `pair --allow provision`
- [x] Helper core: sent only to phones with the grant, results Stored / Rejected / NotPermitted / NotConnected / NoAnswer, 120 s timeout
- [x] `SecretText` redacted in logs and wiped from memory when dropped
- [x] Tray API in `windows/src/provision.rs` (`list_devices`, `send_provision`, `send_calendar_url`)
- [x] Kinds: OpenCode key, GitHub token, Claude key, calendar ICS URL, CalDAV login, generic
- [x] Phone: `Provision` handled in `helper_manager.rs`; unknown, invalid, newer-schema and busy (>4) requests declined without UI
- [x] Confirmation screen (`provision.slint`): PC name, kind, name, CalDAV server and user, value length only; Save and Decline; queue; times out at 110 s
- [x] Storage routing: OpenCode and GitHub to the API keys stores (refetch at once), ICS and CalDAV to calendar accounts, Claude and Generic to named secrets; 13 tests
- [x] Android Back on the confirmation screen should Decline (`launch_ui.rs`)
- [x] ICS URLs move into the encrypted vault, and existing plaintext entries are migrated
- [x] Check every stored secret (OAuth tokens, CalDAV, API keys, helper credentials) is encrypted at rest
- [x] CalDAV Save signs in on the UI thread (blocking); moved to a background thread (tabs confirm and the Calendar Accounts screen)
- [x] Tray: a "Can receive secrets" checkbox in the Pair window (`open_pairing_with(.., provision: true, ..)`)
- [x] Test that an old `helper.json` without `provision` still loads (`old_helper_json_without_provision_still_loads`)
- [ ] End-to-end: send a key from the PC and see it stored on the phone (phone)

## GL-9: AI Usages page

- [x] Research: `GET https://opencode.ai/inference/go/v1/usage` with a Bearer key returns the 5-hour, weekly and monthly %, plus reset times
- [x] Page renamed to "AI Usages" (internal ids unchanged)
- [x] OpenCode Go: 5-hour as the hero, Weekly and Monthly cards, "Limit reached", calm empty and error states
- [x] Settings → API keys page: masked field, Save and Remove, shows only the last 4 characters, stored with Android Keystore AES-GCM
- [x] Fetched on the auto-refresh interval (GL-22), 1 MiB response cap, no unwraps, 15 tests
- [x] The hero subtitle "updated 3…" is cut off; shorten it
- [x] Portrait single-account layout: the "%" collides with the reset line (older bug)
- [x] Real Claude usage via the helper's `claude_usage` module (GL-11.4)
- [ ] Checked on the phone with a real Go key (phone)
- [x] Multiple providers (Claude, Codex, OpenCode Go): the ones in use shown large in a fixed order, the rest as tiles; tap pins, the pill or 5 minutes returns to automatic
- [x] Phone parses `ai.codex`; Claude-only layout removed; previews `usages-one`, `-two`, `-three`, `-pinned`, `-month`
- [x] Helper module `ai.activity`: tokens, replies, sessions and models of the last 7 days from the local transcripts
- [x] Activity card with today's totals, a week chart and model shares; pace line under the 5-hour limit
- [ ] Checked with real Claude and Codex data (phone)

## GL-10: GitHub with a token

- [x] Token field on the Settings → API keys page (masked, last 4 characters shown, Keystore storage)
- [x] One GraphQL query for review requests, my open PRs and PRs merged in the last 7 days; REST for failed runs in the last 24 h
- [x] "Token rejected" on a 401, "Token is missing permission: X" on a 403; rate limits back off for 5 minutes to 1 hour
- [x] Permissions documented. Fine-grained, read-only: Pull requests, Actions, Commit statuses, Metadata. Classic: `repo` (or `public_repo`).
- [ ] Check whether check-run results come through with a fine-grained token (the docs are unclear)
- [ ] Checked on the phone with a real token (phone)

## GL-11: Linux server helper

- [x] PhoneBox inventory and port plan ([docs/phonebox-port-plan.md](docs/phonebox-port-plan.md))
- **GL-11.1 WP-A Scaffolding:** [x] `modules-common` feature · [x] Module declarations · [x] `docs/linux-helper.md`
- **GL-11.2 WP-B1 downloads** (qBittorrent): [x] Module · [x] Tests
- **GL-11.3 WP-B2 media_library** (Sonarr/Radarr activity and upcoming): [x] Module · [x] Tests
- **GL-11.4 WP-B3 claude_usage:** [x] Module (tap file) · [x] Move the tap scripts into glance/scripts
- **GL-11.5 WP-B4 github** (ship and work topics): [x] Module · [x] Tests
- **GL-11.6 WP-C Linux binary:** [x] Register the modules · [x] `*_file` secrets · [x] Compose example · [x] systemd unit
- **GL-11.7 Linux check:** [x] Lints clean for Linux, tests included (from Windows, with the NDK C headers) · [x] Tests pass on Legion (two stale tests and the Dockerfile fixed) · [x] Helper runs there in Docker (`~/glance-helper`) · [x] Port 47800 opened in ufw · [x] Pairing QR code drawn in exact black and white, so terminal themes cannot spoil it · [x] Phone paired
- **GL-11.8 WP-F Phone:** [x] Parse `ai.claude`, `work` and `ship` · [x] Server page sections for downloads, activity and upcoming

## GL-12: Retire PhoneBox

- [x] Port everything useful (GL-9, GL-11)
- [x] Copy LICENSE-PhoneBox (MIT; `media_windows` is derived from relay-rs) into glance/licenses
- [x] Check `config/places.json` against `android/src/places.rs`
- [ ] Move the real `.env` values on the server into secret files
- [x] User confirmed (2026-12-30)
- [x] PhoneBox containers removed from the server
- [ ] GitHub repo `phonebox-config` deleted (needs the `delete_repo` scope)
- [ ] PhoneBox volumes removed from the server

## GL-13: Preview tooling

- [x] Design artifact "Glance pages preview" (one frame, choice of phase, idle fade preview)
- [ ] Refresh the artifact with the redesigned pages and the new art
- [x] Sample data in glance-preview for System, Sessions and Ship

## GL-14: Backlog polish

- [x] Restyle the setup screens
- [x] Portrait check for every page
- [x] Per-page settings (show or hide, art, page options)
- [x] Settings: one shared switch for every on/off option; pages split into Showing and Hidden lists
- [x] Home art stays at full colour in haze, fog, cloud, rain and snow (only a storm tints it)
- [x] Calendar page follows the Theme setting
- [x] Add world clocks from the World page
- [x] Remove the unused NotoSans fonts

## GL-15: Commit and release hygiene

- [x] `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -D warnings` pass (fmt clean; clippy clean for every host crate — the Linux helper crate itself only compiles on a Linux host, matching its GL-11 note)
- [x] Commit in logical parts (seven commits: ignore rules, shared, UI, phone, helper, docs, rustix gating)
- [x] Build and install a release APK from the commit
- [x] Release job builds and tests the Windows helper and publishes it as a zip beside the APKs (static C runtime)
- [x] README: install guide for the phone, the PC helper and AI usage
- [x] Release 0.4.0 published and its files checked
- [x] Release 0.4.1 published and its files checked
- [x] Release 0.4.2 published and its files checked
- [x] Release 0.4.3 published and its files checked
- [x] Release 0.4.4 published and its files checked
- [x] Release 0.4.5 published and its files checked
- [ ] Release 0.4.6 published and its files checked
- [ ] Fresh install from the release tried on a phone and PC that never had Glance

## GL-17: Background-thread JNI class loading

- [x] Root cause found: `FindClass`/`call_static_method` from Rust threads attached via `AttachCurrentThread` resolves classes through the bootstrap class loader, so `GlancePairing` and `GlanceActivity` fail to load from worker threads (helper-manager startup, calendar sync worker)
- [x] Cache `Global<JClass<'static>>` refs for both classes in `android_bridge.rs`
- [x] Warm the caches from a new `JNI_OnLoad`
- [x] Route `dataDir`, `secretSave`, `secretLoad`, scanner, haptic and browser sign-in through the cached classes
- [x] Route every remaining class-name JNI site through the caches (platform, storage, calendar_source, permissions, launch, runtime) and warm explicitly on the `android_main` thread (scan F1–F5: in-app updates currently fail from worker threads; `JNI_OnLoad` can run under the boot class loader)
- [x] Rebuild and install the release APK
- [x] work calendar ICS sync works without "secret store bridge failed" (phone)
- [x] Pairing survives a force-stop and restart: `connectedPhones=1` within ~10 s (phone)
- [x] A helper restart auto-reconnects (phone)

## GL-18: Settings → Logs page

- [x] `logs` module: record, clear, snapshot; capped, persisted, thread-safe
- [x] `logs.slint` overlay styled like the permissions page
- [x] LOGS section with a "View logs" button in Settings
- [x] Overlay wiring in `app.slint`, guards in `runtime.rs`, Android Back closes it
- [x] Error sites routed into the store (calendar sync, secret store, pairing, keys, search/location/weather, update)
- [x] Errors appear on the phone after a forced failure (phone)

## GL-19: Pairing screen and UI polish (Kimi agent)

Starts once GL-17 and GL-18 are verified working on the phone.

- [x] Pairing screen: the PERMISSIONS heading no longer overlaps the view/media/actions row (cumulative offsets)
- [x] Pairing screen: the soft keyboard no longer covers the address and code fields (scrollable form + wider, fitting fields)
- [x] New Logs page visually checked in portrait and polished (+ portrait snapshot test)
- [x] Checked on the phone (phone)

## GL-20: Thread-affinity follow-ups (from the GL-17 scan)

Deferred findings from the similar-bug scan; fix after GL-17/GL-18 are verified.

- [x] Microsoft sign-in removed; Outlook and Microsoft 365 use an ICS link. A saved Microsoft account and its login are cleaned up on the first start
- [x] `add_provisioned` no longer builds a blocking client on the UI thread
- [x] Device-calendar snapshot fetched off the UI thread (1 s ticker path)
- [x] Calendar cache JSON (≤ 4 MB) load/save off the UI thread
- [x] Keystore saves and mask refreshes off the UI thread (keys, provision, remote)
- [x] Calendar vault Keystore calls off the UI thread (accounts screen, provisioned ICS and CalDAV)
- [x] Sync and the accounts screen no longer undo each other's vault changes
- [x] Paired-helper credentials loaded off the UI thread at startup (`PairingStore::load`)
- [ ] Accounts and pairings still work on the phone after both moves
- [x] Music cover JPEG decode off the UI thread; drop the thread-local shown-cover cache
- [x] `shared/helper` GitHub TLS config: stop caching a permanent failure in the OnceLock

## GL-22: Auto-refresh preference and per-page refresh

- [x] REFRESH section in Settings with a 1–60 min cycle control; the interval persists (`render_settings` now serializes it)
- [x] Weather and device-calendar healthy cadences honor the interval (failure backoffs unchanged)
- [x] Round `↻` refresh buttons on the eight network-backed pages wired to existing triggers
- [x] GitHub and OpenCode Go cadence follows the setting (failures still wait at least 5 min)
- [x] Music/System buttons ask the helper to resend its values, or reconnect at once
- [ ] New cadence and buttons checked on the phone (phone)
- [x] Checked on the phone: REFRESH control, cadences and the pairing layout verified; the `↻` glyph buttons are wired and tested but want one human glance (phone)

## GL-21: Helper stored-secrets tab (Windows Hello)

- [x] DPAPI `secrets.rs` store (was already in)
- [x] "Stored secrets" tab: names + masked last-4, Reveal gated by `UserConsentVerifier`; refuses when Hello is not set up
- [x] Worker-thread WinRT call with `WM_HELLO` hand-off; 82 helper tests pass, clippy clean
- [ ] Interactive check: the Hello prompt needs the user's biometrics (user)

## GL-23: Worst-case data and motion pass

- [x] `GLANCE_PREVIEW_STATE=worst`, `worst-server` and `one`: the least kind data on every page, kept as a test
- [x] Fixed what broke: untitled events, Ship rows, server rows, wide System figures, 0%/100% rounding, reseller model names, upright AI Usages title, Home and Focus
- [x] Page swipe: flicks count, the page keeps the finger's speed, can be caught on the way, and resists at the ends
- [x] World dial settles on a spring from the finger's speed and redraws only its own page while turning
- [x] Shared motion tokens; tiles sink under a finger
- [x] New build on the phone; a page swipe settles there
- [x] Pages draw back into rounded, dimmed cards and the next one comes forward, following the finger
- [x] AI Usages with real data looks right on the phone (user)
- [x] Ghost buttons on Music are gone (user)
- [x] New page transition on the phone, confirmed by the user
- [x] Music is the second page, after Home
- [ ] Feel of the dial and tiles confirmed on the phone (user)

## GL-24: Library page and Home feed

- [x] Helper: `upcoming` covers the week's episodes, later premieres and movies, with `anime` and `premiere`
- [x] Library page, after System in the order: downloads with progress (recent arrivals when idle), This week, Coming later
- [x] Home feed card: the next and the latest two of meetings, shows and movies
- [x] Previews in both orientations (`GLANCE_PREVIEW_STATE=library`)
- [x] Library and the Home feed read the helper that has the media modules, whichever helper is selected
- [x] Real calendar and recent arrivals on the phone, paired with Legion
- [x] qBittorrent 5 answered 404 to the helper: the request line now has the path alone; stalled and queued torrents are listed too
- [x] Redesign approved: Home with the big clock and one strip along the lake; Library with one big figure (fastest download, else the next episode) over three cards
- [x] Release names shown as titles ("Frieren", "S02E05"); checked in all four phases, upright, empty and with Nepali digits
- [x] New Home and Library seen on the phone (phone)
- [ ] A download in progress seen on the phone (phone)
- [x] QR scanner: continuous focus, exposure by the middle, unstretched preview, washed-out and inverted codes
- [ ] QR code scanned from the terminal (phone)

## GL-25: Night clock, page ring and Home button

- [x] Night clock from the light sensor: below 3 lux for 30 s dims to time and date, above 15 lux or a touch brings the page back
- [x] Pages are a ring; Custom pages can be swiped too
- [x] Pages cycle every 15 s when left alone; time per page and "Stay on one page" in Settings → WHEN IDLE
- [x] Dragging up from the bottom goes Home instead of opening All apps (still under Shortcuts)
- [x] Home button on every page
- [x] Ring, gesture and button checked on the phone (phone)
- [ ] Night clock checked in a dark room (phone)

## GL-26: Downloads for every platform

- [x] Windows: one `glance-helper-windows-x64.exe` instead of a zip
- [x] Linux: `linux/package.sh` packs static `x86_64` and `aarch64` builds
- [x] Mac: system and media modules (`shared/helper/src/modules/macos.rs`), settings written on the first start
- [x] Mac: menu bar app with pairing code, paired phones, settings, log and start at login (`mac/GlanceHelper.swift`)
- [x] Mac: `mac/package.sh` makes one `.dmg` for Apple silicon and Intel
- [x] Release workflow builds, checks and publishes all of them
- [x] Workflow run on GitHub: `.dmg` built and the app started there
- [ ] Mac helper tried on a real Mac with a phone

## GL-27: Choosing the computer, lock clock and Home gesture

- [x] A computer per use (Music, Shortcuts, AI usage, Library); Automatic is the PC on the USB cable
- [x] Shortcuts open apps on the PC through the helper's `actions` module and name the PC they use
- [x] Music shows the USB PC's track again; Home button beside refresh
- [x] Clock while the phone is locked: weekday above the time, also on phones without a lock screen
- [x] Home bar at the bottom; the page shrinks and follows the finger on the way to Home
- [x] Library as a week calendar
- [x] Calendar events carry the account's name in place of "ICS feed"
- [x] Music, AI Usages, Library, gesture and lock clock seen on the phone (phone)
- [x] Shortcuts shows the tiles of the PC with the new helper (phone)
- [ ] A tile opens its app on the PC (user)
- [ ] Lock clock on a phone with a PIN (phone)
- [ ] Android's buttons still show beside the lock clock right after waking, and MIUI's "Don't cover the earphone area" can cover it (phone)

## GL-28: Settings in groups

- [x] Mockup approved by the user
- [x] Six groups (Display, Pages, Places & weather, Accounts, Computers, General) with submenus
- [x] Choices shown side by side and picked directly, in place of buttons that step through them
- [x] Back goes one submenu up; the World clock page opens its places directly
- [x] Seen on the phone (phone)

## GL-29: Windows helper window and icons

- [x] New window in Slint, light and dark: Phones, Pair a phone, Send a secret, Stored secrets, Settings, Log
- [x] Every page filled and drawn in a test (`GLANCE_HELPER_PREVIEW` writes the pictures)
- [x] One icon set for the phone app and the helpers, from `assets/icons`
- [x] New helper runs on the PC, and the phone connects to it
- [ ] Pairing, sending a secret and Windows Hello tried in it (user)

## GL-30: The same window on Linux and the Mac

- [x] Window shared by all three systems (`shared/helper-ui`)
- [x] `desktop/`: phones, pairing, settings and log through the helper's control socket
- [x] Helper: `log` and `restart` requests, connection of each phone, `enabled = false` per module
- [x] Linux: one AppImage for x86_64 and ARM with the helper inside, run as a user service
- [x] Mac: the menu bar app opens the window; its own pairing window is gone
- [x] CI builds all downloads and starts the Linux and Mac apps
- [ ] Tried on a real Linux desktop and a real Mac (user)

## GL-31: Locking a page

- [x] Double tap beside the controls stops the cycling, the next one lets it go
- [x] Padlock at the bottom while locked
- [x] Tried on the phone (phone)

## GL-32: Custom page removed

- [x] Page, editor and its code removed; Library takes its number
- [x] Seen on the phone (phone)

## GL-33: Texts cut off after the app comes back

- [x] Cause found: Slint 1.19.1 drops its text measurements with the window (slint-ui/slint#15205)
- [x] Patched renderer in `third_party/i-slint-renderer-skia`
- [ ] Remove the patch with the next Slint release
- [ ] New APK installed; weather still whole after its values change (phone)

## GL-34: Updating from inside the app

- [x] Install and Download work again after a failure (the buttons did nothing)
- [x] An intact download is kept and used again, also after the app restarts
- [x] The permission message says to accept the warning
- [x] "Reset updates" resets only the updates (it erased cities, Home and every other setting)
- [ ] An update installed from inside the app (phone)

## GL-35: Settings of the phone from the helper window

- [ ] Phone sends its settings to the paired helper and takes changes from it
- [ ] Helper window: Home and cities with search, clock, theme, pages, night clock, sources, refresh
- [ ] Same page on Linux and the Mac
- [ ] Tried with the phone (phone)

## GL-36: Settings come back after a reinstall

- [x] Phone sends its settings to every paired helper when they change; no keys, logins, position or update address
- [x] Helper keeps them per phone (`phone-settings/`), also after unpairing, and finds them again by make and model
- [x] After pairing, the phone asks before it restores them
- [x] Older helpers and phones are left alone (`settingsBackup` in `welcome`)
- [ ] Reinstalled and restored with the real phone and PC (phone)

## GL-37: Sent secrets kept on the PC

- [x] Cause found: nothing ever called `save_secret`, so "Stored secrets" was always empty
- [x] A secret is kept, encrypted, once a phone has stored it; Remove button
- [ ] New helper installed; a sent secret shows up in the list (user)

## GL-38: Music page when a new song starts

- [x] Turns to Music from any other page; not while locked, dark, touched, on an open screen or on a page held by a double tap
- [x] Switch in Settings → Pages
- [ ] Tried on the phone (phone)

## GL-39: Usage and GitHub without keys

- [x] Helper: OpenCode Go limits with the login OpenCode saved (`ai.opencode`)
- [x] Helper: OpenCode tokens, sessions and models in `ai.activity`, and its part in the week chart
- [x] Helper: GitHub through `gh auth token`; `token_file` stays for servers
- [x] Phone takes all of it from the helper; its own OpenCode and GitHub requests removed
- [x] "Pinned" on AI Usages no longer lies under the Home button
- [ ] Linux and Mac helpers compiled and tested (CI)
- [ ] New app and helper installed; OpenCode and GitHub show up (phone)

## GL-40: Only calendars are entered or sent

- [x] API keys page removed from the phone
- [x] Phone refuses every sent item that is not a calendar link or CalDAV login
- [x] Helper window and tray: "Send a calendar" with those two kinds
- [ ] Decide whether the app should wipe keys saved by earlier versions (user)

## GL-41: Screenshots in the README

- [x] Invented titles, repositories and weather in the preview's sample data
- [x] Pictures in `docs/screenshots/`, without real names

## GL-42: Mediarium in place of Sonarr and Radarr

- [x] Helper asks Mediarium where Sonarr or Radarr is not configured or does not answer
- [x] Config keys, examples and docs; phone shows "Mediarium" as the source
- [x] Mediarium key made and the new helper running on Legion
- [ ] Library page shows its calendar and arrivals (phone)
