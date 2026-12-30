#!/usr/bin/env bash
# Builds the Linux desktop app, the window with the helper inside, as
# dist/glance-helper-linux-<arch>.AppImage for the machine it runs on.
# Needs Rust, pkg-config and the fontconfig headers.
set -euo pipefail
cd "$(dirname "$0")/.."

arch=$(uname -m)
tool_version=1.9.1
work=target/appimage
app="$work/AppDir"
rm -rf "$work"
mkdir -p "$app/usr/bin" "$app/usr/share/icons/hicolor/128x128/apps" dist

cargo build --release --locked -p glance-helper -p glance-helper-desktop
target_dir=${CARGO_TARGET_DIR:-target}
install -m 755 "$target_dir/release/glance-helper" "$target_dir/release/glance-window" "$app/usr/bin/"
strip "$app"/usr/bin/*

cp shared/helper-ui/ui/logo.png "$app/glance-helper.png"
cp shared/helper-ui/ui/logo.png "$app/usr/share/icons/hicolor/128x128/apps/glance-helper.png"
cp linux/glance-helper.desktop LICENSE "$app/"
ln -s usr/bin/glance-window "$app/AppRun"

curl -fsSL --retry 5 -o "$work/appimagetool" \
    "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-$arch.AppImage"
chmod +x "$work/appimagetool"
ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$work/appimagetool" --no-appstream \
    "$app" "dist/glance-helper-linux-$arch.AppImage"
