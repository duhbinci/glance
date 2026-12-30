# Android signing, release and update guide

This guide covers signed APK builds, release verification, the update manifest and updating a phone in place. Commands use generic placeholders; keep real keystores, passwords and phone details out of the repository.

## Identifiers that must never change

An update installs over the old app only when these stay fixed:

- Package id: `dev.duhbinci.glance`
- Android signing key and certificate
- Installer id / product id used by the store and Android package manager
- Shared workspace version (`[workspace.package].version` in `Cargo.toml`) and release tag `vX.Y.Z`

Never generate a new release key. Losing the key forces every user to uninstall and pair again. Keep an offline backup of the keystore, alias, password and certificate fingerprint.

## Create the release keystore (once)

Create a keystore with one key so `cargo-apk2` / `apksigner` can select it without further alias flags:

```sh
keytool -genkeypair -v \
  -keystore glance-release.keystore \
  -alias glance \
  -keyalg RSA -keysize 4096 -validity 10000 \
  -storetype PKCS12
```

Record the certificate fingerprint:

```sh
keytool -list -v -keystore glance-release.keystore -alias glance
```

Back up the keystore offline; never commit it. For GitHub Actions add repository secrets:

- `ANDROID_KEYSTORE_BASE64`: `base64 -w0 glance-release.keystore`
- `ANDROID_KEYSTORE_PASSWORD`: the keystore password

Workflows triggered from outside pull requests or non-tag branches use a temporary CI key and must not receive the release secrets.

## Build APKs locally

Requirements (CI pins the same versions): JDK 17, Android SDK platform 36, build-tools 36.0.0, NDK `30.0.16248370`, Kotlin compiler 2.5.0, `cargo-apk2` and the Rust targets `aarch64-linux-android` and `armv7-linux-androideabi`.

For a desktop preview debug APK on the host ABI:

```sh
cargo apk2 build --lib
```

For signed release APKs, set `CARGO_APK_RELEASE_KEYSTORE` and `CARGO_APK_RELEASE_KEYSTORE_PASSWORD`, then build one APK per ABI. A clean output name per ABI is required because both builds use `target/release/apk/glance.apk`:

```sh
cd android
cargo apk2 build --release --target armv7-linux-androideabi --lib
cp ../target/release/apk/glance.apk ../dist/glance-armeabi-v7a.apk
cargo apk2 build --release --target aarch64-linux-android --lib
cp ../target/release/apk/glance.apk ../dist/glance-arm64-v8a.apk
```

`cargo-apk2` supports `FORCE_SKIA_BUILD=1` and `SKIA_SOURCE_DIR` for building Skia from source, which the release workflow uses for the 32-bit ARM build. Both ABI builds must use the same release keystore.

## Release verification

The Android workflow (`android-release.yml`) builds both ABIs and the Windows, Mac and Linux helpers on every change and runs these checks before publishing:

1. `scripts/verify_android_apk.py` verifies package id, version name, exact single native ABI, `minSdkVersion` 24, `targetSdkVersion` 36, non-debuggable manifest, required permissions, APK signature and signing certificate digest.
2. The tag `vX.Y.Z` must match the workspace package version.
3. Both ABI APKs must have the same signing certificate digest.
4. `manifest.json` and `SHA256SUMS` are generated from the verified APK metadata and uploaded with the APKs.
5. The `windows-helper` job tests the helper, builds it with a static C runtime and uploads it as `glance-helper-windows-x64.exe`. `linux-helper` runs `linux/package.sh` for `x86_64` and `aarch64`. `mac-helper` runs `mac/package.sh`, which makes one `.dmg` for Apple silicon and Intel, and starts the app from it. The Windows and Mac programs are not signed with a paid certificate.
6. The release job checks every file exists and `sha256sum --check SHA256SUMS` passes before publishing `glance-armeabi-v7a.apk`, `glance-arm64-v8a.apk`, the four helper downloads, the Claude Code status line scripts, `manifest.json` and `SHA256SUMS` together. A failed build publishes nothing.

Run the verifier locally against a built APK (use `--allow-debug` only for debug APKs):

```sh
python3 scripts/verify_android_apk.py \
  --apk dist/glance-arm64-v8a.apk \
  --aapt2 "$ANDROID_SDK_ROOT/build-tools/36.0.0/aapt2" \
  --apksigner "$ANDROID_SDK_ROOT/build-tools/36.0.0/apksigner" \
  --abi arm64-v8a --version 0.1.0
```

## Update manifest

The release job generates schema 1 at `manifest.json`:

```json
{
  "schema": 1,
  "version": "0.2.0",
  "notes": "Glance 0.2.0",
  "published_at": "2026-12-16T00:00:00Z",
  "artifacts": [
    {
      "abi": "arm64-v8a",
      "url": "https://github.com/duhbinci/glance/releases/download/v0.2.0/glance-arm64-v8a.apk",
      "sha256": "64 lowercase hex characters",
      "size": 12345678,
      "signer_sha256": "64 lowercase hex characters"
    }
  ]
}
```

The app reads the default manifest from:

`https://github.com/duhbinci/glance/releases/latest/download/manifest.json`

Manifest rules enforced by `shared/core/src/update.rs`:

- Maximum 256 KiB, schema 1, at most 16 artifacts, unique ABI names.
- Versions are semantic versions; a release is only offered when newer than the installed version.
- Every artifact URL must be HTTPS, 2048 characters or fewer.
- `sha256` (and `signer_sha256` when present) must be 64 hexadecimal digits; `size` is bounded and must be exact.
- The app selects the artifact matching `Build.SUPPORTED_ABIS[0]`; if the release has no APK for that ABI it reports that the device is not supported instead of downloading another ABI.

## In-app update flow

Open Settings from Home, then **General → Updates → Check now**. **General → About** shows the app version, MIT licence, the Slint `AboutSlint` widget and Slint royalty-free licence notice.

1. **Check** downloads the manifest over HTTPS in Android, then Rust parses and evaluates it. Successful checks update the last-checked timestamp in `update-settings.json`; automatic checks run on start when enabled and older than 24 hours.
2. **Download** fetches the selected ABI APK to the app cache. Rust checks the exact size and SHA-256 digest from the manifest before the file can be installed. A failed check deletes the file and keeps the download retryable.
3. **Install** checks that:
   - the downloaded file parses as an APK for `dev.duhbinci.glance`;
   - its signing certificate matches the currently installed app's certificate;
   - Android allows this app to install unknown apps (the first time Android opens its settings page for this permission).
4. Android's `PackageInstaller` session then asks the user to confirm the update. This installs in place without uninstalling, so settings, accounts, custom pages, paired helpers and databases stay in place.
5. The first updates use full APKs. Delta patches are not used until measured worthwhile (see plan section 15).

`REQUEST_INSTALL_PACKAGES` and `INTERNET` are declared in the manifest. No downloaded code is run by Glance itself; Android installs the signed APK.

## Data and settings persistence

App files live in the Android private files directory and are never removed by an in-place update:

- Existing app settings live in `settings.json` (managed by `android/src/settings.rs`, with versioned migrations).
- Update preferences live in `update-settings.json` managed by `shared/core/src/settings.rs`:
  - Schema 1 → schema 2 migration adds update preferences while keeping clock preferences.
  - Before rewriting a migrated or saved file, the previous file is copied to `update-settings.json.bak`.
  - Writes go through a temporary file in the same directory and are atomically renamed; a failed migration leaves the original file untouched and restores it if replacement fails.
  - Corrupt or newer-schema files are reported without being overwritten.
  - A valid schema-1 file from an older build therefore keeps its clock settings after an update.
  - **Reset updates** clears update settings (two taps: first arms confirmation) while leaving other app data alone.

## Testing an update from an older version

Unit tests cover schema migration, manifest validation, version comparison, digest checks and update state transitions. On a phone or emulator, use the device script:

```sh
scripts/test_android_update.sh old/glance-arm32.apk new/glance-arm32.apk 0.2.0
```

It installs the older APK, launches it once, installs the new APK with `-r` (never uninstalling), confirms the version and package data directory survive, and for debuggable builds compares the files under the app's `files` directory with `run-as`. Before relying on a release, also open Settings after the update and confirm saved places, accounts, custom pages and paired helpers are still present, then place a test meeting/track to confirm app data remains intact. Record the old and new versions tested on the real POCO C31 in the milestone notes; a release build cannot use `run-as`, so the release check also needs a manual look at the Settings page and pairing screen.

## Switching over from PhoneBox

Do this only after the in-place update has been verified on the phone:

1. Install Glance and complete first-run setup; configure pages, calendars, helpers and accounts.
2. Verify Glance is the selected Home app, survives a reboot, and shows the safe screen after a crash loop.
3. Keep the stock launcher installed as recovery. Do not uninstall PhoneBox until all 11 pages have been checked on the phone against plan section 4.
4. Remove PhoneBox from the phone (uninstall the app and remove its shortcut/widgets), then reboot and confirm no PhoneBox process or service starts (`adb shell ps -A | grep -i phonebox`, plus Android's running services screen). PhoneBox containers on computers are separate and are retired with their own helper migration.
5. Keep the release keystore backup offline; future updates from this repository replace the installed APK without losing data.
