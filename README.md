# Glance

Turns an Android phone into a wall display and launcher: clock, weather, world clock, calendar, focus timer, music controls, PC stats, AI usage, GitHub activity and pages you build yourself. A small helper on your Windows PC, Mac or Linux server feeds it music, system figures, AI usage and downloads.

It is an early version. Everything stays between your phone, your PC and the services you add; there is no Glance account or server.

## Install on the phone

Android 7.0 or newer. Download from [the latest release](https://github.com/duhbinci/glance/releases/latest):

- `glance-arm64-v8a.apk` for most phones
- `glance-armeabi-v7a.apk` for older 32-bit phones

Open the file, allow your browser to install apps when Android asks, and start Glance. The clock, world clock, weather and focus timer work right away. Swipe sideways to change pages and drag up from the bottom to go Home, where the button at the top right opens Settings. Double-tap an empty part of a page to keep it there: a padlock shows at the bottom and pages stop cycling until the next double tap. Later versions install from **General → Updates** there.

Optional, all in Settings:

- **Calendars**: Google, iCloud or another CalDAV account, or an ICS link (Outlook and Microsoft 365 can publish one).
- **API keys**: a [GitHub fine-grained token](https://github.com/settings/personal-access-tokens) for reviews, merged pull requests and failed runs, and an OpenCode Go key for its usage. Keys are encrypted with the Android Keystore.

## Connect a Windows PC

1. Install `adb`, Google's tool for talking to a phone over USB. In a terminal: `winget install Google.PlatformTools`
2. On the phone, turn on **USB debugging** in Android's developer options, connect the cable and accept the question about this computer.
3. Download `glance-helper-windows-x64.exe` from [the latest release](https://github.com/duhbinci/glance/releases/latest), put it where it can stay, and start it. It lives in the system tray. The program is not signed, so Windows may warn about it: **More info**, then **Run anyway**. `SHA256SUMS` in the release lets you check the download.
4. In the tray menu choose **Pair a phone…** and show a code. On the phone open the pairing screen in Settings and scan it, or type the address and code.
5. Choose **Start with Windows** in the tray menu if you want.

If the helper does not find `adb`, set its path under **Settings…** in the tray menu.

### AI usage

The helper counts the tokens, replies and sessions of Claude Code and Codex from the files they keep on your PC. Only counts and model names go to the phone. Codex limits also work without setup.

Claude Code tells its plan limits only to its status line. To show them, download `claude-usage-tap.ps1` (`claude-usage-tap.sh` on Mac and Linux) from the release and let it pass them on, in `~/.claude/settings.json`:

```json
{
  "statusLine": {
    "type": "command",
    "command": "powershell -NoProfile -ExecutionPolicy Bypass -File \"C:/path/to/claude-usage-tap.ps1\""
  }
}
```

If you already have a status line, add its command at the end of that line; it keeps working. The limits appear after Claude Code's next reply.

## Connect a Mac

For macOS 13 or newer, on Apple silicon and Intel. The phone and the Mac must be on the same network.

1. Download `glance-helper-macos.dmg` from [the latest release](https://github.com/duhbinci/glance/releases/latest), open it and drag **Glance Helper** to Applications.
2. Start it. The app is not signed with an Apple certificate, so macOS stops it the first time: open **System Settings → Privacy & Security** and choose **Open Anyway**.
3. Its window opens the first time; later it lives in the menu bar. Choose **Pair a phone**, show the code and scan it with the phone.
4. Allow it to control Music or Spotify when macOS asks, for the Music page. Choose **Start at login** if you want.

## Connect a Linux desktop

The phone and the computer must be on the same network.

1. Download `glance-helper-linux-x86_64.AppImage` or, for ARM, `glance-helper-linux-aarch64.AppImage` from [the latest release](https://github.com/duhbinci/glance/releases/latest) and put it where it can stay.
2. Allow it to run (`chmod +x`, or **Properties** in the file manager) and start it.
3. Choose **Pair a phone**, show the code and scan it with the phone. The helper goes on when you close the window; **Start when I log in** is under **Settings**.

## Linux server

The [Linux helper](docs/linux-helper.md) reports system, Docker and download figures and the calendar of your shows and movies. Download `glance-helper-linux-x86_64.tar.gz` or, for ARM, `glance-helper-linux-aarch64.tar.gz` from the release; it holds one program without dependencies, a systemd service and example settings.

## Development

Rust and [Slint](https://slint.dev), with a little Kotlin. `cargo run -p glance-android --bin glance-preview` opens the app on a computer. See [the plan](docs/plan.md), [the design system](docs/design-system.md) and [releases](docs/android-release.md).

[MIT licence](LICENSE)
