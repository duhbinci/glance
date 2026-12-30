# Milestones

The to-do list, split by platform. **Android comes first**, up to the line marked *Android is usable*. The design behind each item is in [plan.md](plan.md).

## How a milestone is finished

1. The coder works through the open items, and runs `cargo fmt`, `cargo clippy` and `cargo test`.
2. The reviewer reads every change, repeats the checks and tries the *Done when* line. Problems go back to the coder.
3. After approval the coder ticks the items here, commits with the milestone's number in the message, and pushes to `main`.

A milestone is never pushed half done. An item that needs a real phone is ticked only after it worked on that phone. Work in `shared/` belongs to the first milestone that needs it, so nothing is built before something uses it.

## Order

| Step | Milestones | Result |
|---|---|---|
| 1 | A1 to A6 | **Android is usable** as the daily launcher, without any helper |
| 2 | L1, A7 | Server page |
| 3 | W1 or M1, A8 | Music, System and Shortcuts |
| 4 | A9, L2, A10 | All calendars, Claude, Sessions and Ship |
| 5 | A11, A12 | Custom pages, updates, PhoneBox retired |
| 6 | I1 to I3 | iPhone |
| 7 | R1 | Public release |
| 8 | T1 | SpringBoard tweak |

W2 and M2 can be done any time after step 3.

## Android

### A1: the app in a desktop window

Needs no phone, so it can start now.

- [ ] Cargo workspace with shared lint rules.
- [ ] `shared/core`: page models for the clock and the world clock, with time passed in and never read inside.
- [ ] `android/`: Slint app with a desktop preview that opens it at 1600x720.
- [ ] Home page with clock and date, and World clock page with the dial and a city list.
- [ ] Swiping between pages, page dots, safe area, text that scrolls when too long.
- [ ] The preview can save a picture of a page at a fixed time.

**Done when:** both pages work in the window, dragging the dial does not change the page, and the saved pictures are correct.

### A2: on the POCO C31

Decides whether Slint stays.

- [ ] JDK, Android SDK and NDK on the development machine.
- [ ] Android version and supported ABIs of the phone.
- [ ] Gradle project, and an APK that installs over the previous one.
- [ ] Nepali text is correct, including joined characters.
- [ ] Kotlin bridge: one permission request answered in Rust.
- [ ] Speed, memory and idle CPU measured with a city scene, the dial and scrolling text.
- [ ] CI builds the APK.

**Done when:** 95% of frames take under 20 ms, idle CPU stays under 3%, memory stays under 250 MB, and it runs 24 hours without a crash. If Slint misses this, the interface moves to Jetpack Compose over the same Rust code.

### A3: launcher

- [ ] Home app, also after a reboot and under MIUI.
- [ ] App drawer: search, favourites, icons, hide, app info, uninstall.
- [ ] Full screen, awake while charging.
- [ ] Safe screen after three crashes within a minute, with the app list, settings and *Use the old launcher*.

**Done when:** the phone restarts into Glance, every installed app can be opened, and a forced crash loop reaches the safe screen.

### A4: Home

- [ ] `shared/core`: storage with numbered migrations, settings, and values marked fresh, stale or missing.
- [ ] `shared/weather`: Open-Meteo with the wttr.in fallback, place search, sun and moon.
- [ ] Places: add, reorder, delete, set Home, import and export.
- [ ] Home from current location, approximate only.
- [ ] Bikram Sambat date, Nepali digits and clock format as options.
- [ ] Home art drawn in Rust.
- [ ] First-run setup.

**Done when:** a new install reaches a working Home page by itself, and with Wi-Fi off it shows the last weather marked as old.

### A5: World clock and Focus

- [ ] World clock with saved places and weather per city.
- [ ] Scenes for two cities, and a generic skyline for the rest.
- [ ] Focus timer that survives a restart.

**Done when:** screenshots next to PhoneBox are approved.

### A6: calendars on the phone

- [ ] `shared/calendar`: one event type, merging of duplicates, rules for the next meeting.
- [ ] Accounts on the phone through the system calendar, several per provider.
- [ ] *Add account*, which opens Android's own screen.
- [ ] Choose, colour and hide calendars.
- [ ] Calendar page, next meeting on Home, today's events on Focus.

**Done when:** two Google accounts run together and match Google Calendar, including moved and cancelled recurring meetings.

---

**Android is usable.** Glance is the launcher on the POCO for a week. PhoneBox stays installed until A12.

---

### A7: pairing and Server (needs L1)

- [ ] Secret storage behind the Android Keystore.
- [ ] Pairing by QR code and by typed code.
- [ ] Connection to several helpers, with reconnect and helper list.
- [ ] Helpers announce themselves on the network, and the phone finds a paired one again after its address changed.
- [ ] Server page with a server picker, and alerts on Home.

**Done when:** the phone pairs by QR code, and reconnects by itself after a reboot and after the helper's address changed.

### A8: Music, System, Shortcuts (needs W1 or M1)

- [ ] Music page with cover, progress, buttons and volume.
- [ ] System page with GPU figures.
- [ ] Shortcuts page with helper actions and phone apps.

**Done when:** play, pause, next and volume respond in under 300 ms while the server's helper is off.

### A9: more calendars

- [ ] Work Outlook account: does the company allow it? Can be tested earlier.
- [x] Several accounts (Outlook and Microsoft 365 through an ICS link).
- [ ] iCloud and other CalDAV servers, with monthly and yearly repeats.
- [ ] ICS link as a fallback.

**Done when:** Google, iCloud and ICS accounts run together for a week and match their own calendars.

### A10: Claude, Sessions, Ship (needs L2)

- [ ] Claude page with several accounts.
- [ ] Sessions page with AI sessions and GitHub reviews.
- [ ] Ship page with merged pull requests, deploys and failed runs.

**Done when:** two Claude accounts show separate figures, with their age.

### A11: custom pages

- [ ] Page format, widgets, and a placeholder for missing values.
- [ ] Editor on the phone, import and export.
- [ ] Values from a helper's `custom` module.

**Done when:** a simple Server page is rebuilt on the phone without touching code.

### A12: updates and switch over

- [ ] Signed release APK and in-app updates that keep all data.
- [ ] Update tests from older versions.
- [ ] Every page checked against section 4 of the plan.
- [ ] PhoneBox removed from the phone.

**Done when:** an update installs over the old version with nothing lost, and no PhoneBox process runs anywhere.

## Linux

### L1: server helper

- [ ] `shared/protocol`: messages, pairing code and secrets.
- [ ] `shared/helper`: TLS server, certificate, pairing, one credential per phone, topics and commands.
- [ ] `system` and `docker` modules, ported from the old setup.
- [ ] `glance-helper run`, `pair`, `devices`, `revoke` and `status`.
- [ ] Docker image for `amd64` and `arm64`.

**Done when:** a test client pairs and shows live figures, and a wrong certificate, a used code and a revoked phone are each refused by a test.

### L2: the other modules

- [ ] `downloads`, `media-library` and `github`, ported from the old setup.
- [ ] `claude-usage` per Claude profile.
- [ ] `ai-sessions`.

**Done when:** the figures match the old helper running beside it.

## Windows

### W1: tray helper

- [ ] Win32 tray menu with *Pair a phone*, *Paired phones* and *Actions*.
- [ ] Media control, system figures with GPU, and actions.
- [ ] Start at login.

**Done when:** the phone controls music and runs an action on the PC.

### W2: installer and the rest

- [ ] Claude usage and AI sessions.
- [ ] `.exe` installer, and self-update that returns to the old version if the new one does not start.

**Done when:** an installed helper updates itself and stays paired.

## Mac

Needs a Mac or a macOS build on GitHub.

### M1: menu bar helper

- [x] The Rust helper runs as its own program inside the app; the Swift menu talks to it over the local socket, so no FFI is needed.
- [x] Menu with *Pair a phone* and *Paired phones*.
- [ ] *Actions* in the menu.
- [x] Media control (Music and Spotify) and system figures.
- [x] Start at login.

**Done when:** the phone controls music on the Mac.

### M2: installer and the rest

- [ ] Claude usage and AI sessions.
- [ ] `.dmg` for Apple silicon and Intel, and self-update.

**Done when:** an installed helper updates itself and stays paired.

## iPhone (jailbroken)

Needs a Mac or a macOS build on GitHub.

### I1: proof on the 6s Plus

- [ ] SwiftUI World clock page for iOS 15, with its data from Rust.
- [ ] Install method on the jailbroken phone, checked after a reboot and after 7 days.

**Done when:** it meets the same speed limits as A2.

### I2: the app

- [ ] Keychain, location, camera, system calendars and sign-in.
- [ ] All built-in pages, settings and pairing in SwiftUI, also in portrait.
- [ ] Custom page widgets.

**Done when:** pairing, Home, Music and Calendar work for a week.

### I3: install and update

- [ ] `.ipa` in every release, with a guide that says it needs a jailbroken iPhone.

**Done when:** a new version installs over the old one with nothing lost.

## Public release

### R1

- [ ] The checklist in section 17 of the plan.
- [ ] Every release publishes `.apk`, `.ipa`, `.exe`, `.dmg`, the Docker image and checksums together.
- [ ] Smaller update downloads, if measuring shows they are worth it.

**Done when:** someone outside installs the app and a helper from the public instructions alone.

## SpringBoard tweak

### T1

- [ ] Prove that SwiftUI works inside SpringBoard on the 6s Plus.
- [ ] Choose the split between the tweak and the app, and the supported jailbreak types.
- [ ] Installed apps, icons and starting them.
- [ ] Honeycomb launcher.
- [ ] Off switch and automatic recovery after a crash.
- [ ] `.deb` package in every release.

**Done when:** the 6s Plus uses Glance as its home screen for a week, and a forced crash brings back the normal one without a computer.
