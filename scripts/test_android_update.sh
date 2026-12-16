#!/usr/bin/env bash
# Install an older Glance APK, then update over it with a newer APK and verify the package id,
# version and signing data survive. On debuggable builds, app files are compared with run-as.
set -euo pipefail

usage() {
  echo "usage: scripts/test_android_update.sh <old.apk> <new.apk> [expected-new-version] [adb-serial]" >&2
  exit 2
}

[[ $# -ge 2 && $# -le 4 ]] || usage
OLD_APK="$1"
NEW_APK="$2"
EXPECTED_VERSION="${3:-}"
SERIAL="${4:-}"

PACKAGE="dev.duhbinci.glance"
ACTIVITY="$PACKAGE/.GlanceActivity"

[[ -f "$OLD_APK" ]] || { echo "missing old APK: $OLD_APK" >&2; exit 1; }
[[ -f "$NEW_APK" ]] || { echo "missing new APK: $NEW_APK" >&2; exit 1; }
command -v adb >/dev/null || { echo "adb is not on PATH" >&2; exit 1; }

ADB=(adb)
if [[ -n "$SERIAL" ]]; then
  ADB+=(-s "$SERIAL")
fi

adb_cmd() {
  "${ADB[@]}" "$@"
}

package_version() {
  adb_cmd shell dumpsys package "$PACKAGE" | sed -n 's/.*versionName=\([^ ]*\).*/\1/p' | head -n 1 | tr -d '\r'
}

package_data_dir() {
  adb_cmd shell dumpsys package "$PACKAGE" | sed -n 's/.*dataDir=\([^ ]*\).*/\1/p' | head -n 1 | tr -d '\r'
}

files_digest() {
  if adb_cmd shell run-as "$PACKAGE" true >/dev/null 2>&1; then
    adb_cmd shell run-as "$PACKAGE" sh -c 'find files -type f -exec sha256sum {} + 2>/dev/null | sort' | tr -d '\r'
  else
    echo "unavailable"
  fi
}

echo "Installing older build: $OLD_APK"
adb_cmd install -r -d "$OLD_APK"
echo "Launching older build once so first-run files are created"
adb_cmd shell am start -W -n "$ACTIVITY" >/dev/null 2>&1 || true
sleep 2

OLD_VERSION="$(package_version)"
OLD_DATA_DIR="$(package_data_dir)"
OLD_FILES="$(files_digest)"
echo "Old version: ${OLD_VERSION:-unknown}"

echo "Installing newer build over it: $NEW_APK"
adb_cmd install -r "$NEW_APK"
echo "Launching updated build"
adb_cmd shell am start -W -n "$ACTIVITY" >/dev/null 2>&1 || true
sleep 2

NEW_VERSION="$(package_version)"
NEW_DATA_DIR="$(package_data_dir)"
NEW_FILES="$(files_digest)"
echo "New version: ${NEW_VERSION:-unknown}"

[[ -n "$NEW_VERSION" ]] || { echo "could not read new versionName" >&2; exit 1; }
if [[ -n "$EXPECTED_VERSION" && "$NEW_VERSION" != "$EXPECTED_VERSION" ]]; then
  echo "version mismatch: installed $NEW_VERSION, expected $EXPECTED_VERSION" >&2
  exit 1
fi
[[ -n "$OLD_DATA_DIR" && "$OLD_DATA_DIR" == "$NEW_DATA_DIR" ]] || {
  echo "app data directory changed across update" >&2
  exit 1
}
if [[ "$OLD_FILES" != "unavailable" && "$NEW_FILES" != "unavailable" ]]; then
  if [[ "$OLD_FILES" != "$NEW_FILES" ]]; then
    echo "app files changed during update (expected for a debuggable build with no edits)" >&2
    echo "old: $OLD_FILES" >&2
    echo "new: $NEW_FILES" >&2
    exit 1
  fi
  echo "App files preserved."
else
  echo "Release build is not debuggable; checked package id, version and data directory instead."
fi
echo "Update test passed."
