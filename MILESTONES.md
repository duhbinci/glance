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
| GL-11 | Linux server helper | In progress | Server stats, downloads, recent activity and more, ported from PhoneBox feeder-rs. Downloads, media library, Claude usage and GitHub modules are built and tested; the phone parses every topic and the Server page shows downloads, activity and upcoming. The Linux binary still needs a run on a Linux machine. |
| GL-12 | Retire PhoneBox | Blocked: user confirmation | Keep what is useful from phonebox-config, then remove the repo. |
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
