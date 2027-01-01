# Milestones

Epics for the current push. The stories and subtasks for each one are in [TODO.md](TODO.md). The long-range plan by platform is in [docs/milestones.md](docs/milestones.md).

Both files are updated as soon as any subtask is finished.

**Status:**

| Status | Meaning |
|---|---|
| Done | Built and checked on the phone (or on the PC, for PC-only work). |
| Built | The code is finished and the tests pass, but it hasn't been checked on the device yet. |
| In progress | Someone is working on it now. |
| Planned | Agreed but not started. |
| Blocked | Waiting on something outside the code (named in the row). |

| Epic | Title | Status | Summary |
|---|---|---|---|
| GL-1 | Apple TV page redesign | Built | Every page uses the frosted Top Shelf look with Inter. The Home, World, Focus and Claude pages were approved. The other pages were reworked after "meh" feedback. |
| GL-2 | Page artwork | In progress | Flat Nepal scenes in four phases (day, dawn, dusk, night). Home, Focus, Sessions, Ship and Claude are new. Music is drawn in the app with the real Annapurna skyline. System, Shortcuts, New York and Tokyo are drawn and wait for a check on the phone. |
| GL-3 | Idle fade (removed) | Built | Removed at the user's request; taps go straight to the controls. |
| GL-4 | Clock and world correctness | Built | Phone time zone instead of UTC. Home and a place in the same zone show once, named after the zone's city (Kathmandu) with that city's art. Nepali digits render on the World page. |
| GL-5 | Calendar accounts screen | Built | Redesigned in the style of the Settings screen. |
| GL-6 | Windows helper: data | Built | Media (GSMTC, volume) and system (CPU, RAM, disk, network, GPU through nvidia-smi) over USB with adb reverse. Code review fixes are in. Not yet run against the phone. |
| GL-7 | Windows helper: tray app | Built | The Win32 tray app replaces the CLI (devices, pair with QR, send secret, settings, logs). Compiles and its tests pass; not yet run on the PC. |
| GL-8 | Encrypted secret transfer | In progress (PC side built) | The helper sends API keys, calendar URLs and CalDAV logins to the phone over the pinned TLS link. The phone asks before saving. |
| GL-9 | AI Usages page | Built | One "AI Usages" page for Claude, Codex and OpenCode Go: providers in use are shown large, the others as tiles that can be pinned. Needs a phone check with real data. |
| GL-10 | GitHub with a token | Built | Ship and Sessions read GitHub with a personal access token, with the minimal permissions documented. |
| GL-11 | Linux server helper | In progress | Server stats, downloads, recent activity and more, ported from PhoneBox feeder-rs. Downloads, media library, Claude usage and GitHub modules are built and tested; the phone parses every topic and the Server page shows downloads, activity and upcoming. It runs in Docker on Legion and its tests pass there and the phone is paired. |
| GL-12 | Retire PhoneBox | In progress | Confirmed by the user; containers removed from the server. The GitHub repo and the server volumes are still to be deleted. |
| GL-13 | Preview tooling | In progress | The design artifact preview, plus sample data in glance-preview for System, Sessions and Ship. |
| GL-14 | Backlog polish | Built | Setup screens share the frosted Top Shelf backdrop, every page is checked in portrait, per-page show/art settings and Add city from the World page are in, and the unused NotoSans fonts are gone. |
| GL-16 | Home page tidy-up and date formats | Built | No card labels. English dates in Latin digits with "AD", Bikram Sambat dates in Devanagari digits, and only the time follows the Latin / Nepali setting. |
| GL-15 | Commit and release hygiene | Built | fmt and clippy clean across the host crates, the work committed in seven logical parts, and a release APK built and installed from that tree. The Linux helper crate still needs a Linux host to compile; pushing to origin is left to the user. |
| GL-17 | Background-thread JNI class loading | Done | Caching global class refs and warming them in `JNI_OnLoad` plus `android_main` fixed both user bugs, verified on the phone: work calendar ICS syncs clean, and pairing survives force-stop/restart plus a helper restart. |
| GL-18 | Settings → Logs page | Done | An overlay listing app errors (time, tag, message), newest first, capped and persisted, with a Clear button, fed by every error site; record → display → clear verified on the phone. |
| GL-19 | Pairing screen and UI polish | Done | Kimi agent fixed the heading/row overlap with cumulative offsets, made the pairing form scrollable with fields that fit their content, and polished the Logs page portrait (new snapshot test); verified on the phone. |
| GL-20 | Thread-affinity follow-ups | In progress | Microsoft token exchange moved off the UI thread, `add_provisioned` no longer does network on the UI thread, and the GitHub TLS config no longer caches failures; calendar vault and paired-helper loading moved too. A check on the phone remains. |
| GL-21 | Helper stored-secrets tab | Built | The tray app lists stored secrets with masked last-4 characters and reveals a value only after Windows Hello agrees; interactive prompt check pending (needs the user). |
| GL-22 | Auto-refresh preference and per-page refresh | Built | A 1–60 minute interval setting drives the weather and calendar cadences, and every network-backed page gets a refresh button; remote cadence and helper-push pages noted as gaps. |
| GL-23 | Worst-case data and motion pass | Built | Every page checked with the worst realistic data and fixed; page swipes and the World dial use springs that follow the finger. Pages change places as cards that follow the finger. The feel of the dial and tiles is for the user to confirm. |
| GL-24 | Library page and Home feed | Built | A Library page with download progress and the calendar of episodes, new seasons and movies, and a strip on Home with what comes next and what arrived. Both pages follow the approved redesign. Shows the real calendar; needs a check with a download running. |
| GL-25 | Night clock, page ring and Home button | Built | A dark room dims the screen to time and date, pages form a ring and cycle when left alone, and dragging up or the new button goes Home. |
| GL-26 | Downloads for every platform | In progress | APKs for 32 and 64-bit phones, a Windows `.exe`, Linux archives for x86_64 and ARM, and a Mac `.dmg`. The Mac helper is written and is built and started on GitHub; it still needs a try on a real Mac. |
| GL-27 | Choosing the computer, lock clock and Home gesture | Built | Each use picks its computer, Shortcuts act on the USB PC, a clock covers the locked phone, and dragging up shrinks the page toward Home. The tiles still need a try with the new PC helper. |
| GL-28 | Settings in groups | Done | Six groups with submenus, from the approved mockup, seen on the phone. |
| GL-29 | Windows helper window and icons | Built | The helper's window is redrawn in Slint for light and dark, and all apps share one icon set. Needs a try on the PC. |
| GL-30 | The same window on Linux and the Mac | Built | All helpers share one window; Linux desktops get an AppImage and the Mac app opens it from the menu bar. CI builds and starts them; needs a try on real computers. |
| GL-31 | Locking a page | Done | A double tap keeps the page and shows a padlock; tried on the phone. |
| GL-32 | Custom page removed | Done | The page and its editor are gone from the app; pages saved earlier stay on the phone unused. |
| GL-33 | Texts cut off after the app comes back | Built | Home showed "…" for the temperature because Slint kept old text widths. A one-line patch of its renderer fixes it; needs a new APK on the phone. |
| GL-34 | Updating from inside the app | Built | Retrying an install or download works, and a finished download is kept. Needs an update tried on the phone. |
| GL-35 | Settings of the phone from the helper window | Planned | Cities, Home and every other phone setting changed from the computer. |
| GL-36 | Settings come back after a reinstall | Built | The paired computer keeps the phone's settings and offers them when it is paired again. Needs a try with the phone. |
| GL-37 | Sent secrets kept on the PC | Built | "Stored secrets" was always empty because nothing saved them. Needs the new helper on the PC. |
| GL-38 | Music page when a new song starts | Built | Another song on the computer turns the phone to Music unless it is locked or in use. Needs a try on the phone. |
| GL-39 | Usage and GitHub without keys | Built | The helper finds OpenCode and GitHub through the logins already on the computer, as it does Claude Code and Codex. Needs the new app and helper; the Linux and Mac parts are compiled only by CI. |
| GL-40 | Only calendars are entered or sent | Built | The API keys page and the other kinds of secrets are gone from the phone and the helper window; calendar links and CalDAV logins stay. |
| GL-41 | Screenshots in the README | Built | Drawn by the preview tool with made-up data. |
| GL-42 | Mediarium in place of Sonarr and Radarr | Done | The helper uses whichever of them is running, and runs on Legion. Its arrivals and calendar were seen on the phone's Library page. |
