#!/usr/bin/env bash
# Builds "Glance Helper.app" for Apple silicon and Intel and packs it as dist/glance-helper-macos.dmg.
# Needs a Mac with Xcode's command line tools and Rust. Signed ad hoc only: there is no Apple
# developer certificate, so macOS asks before the first start (see README.md).
set -euo pipefail
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=13.0
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
test -n "$version"
work=target/mac
app="$work/image/Glance Helper.app"
rm -rf "$work"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$work/AppIcon.iconset" dist

rust=()
window=()
swift=()
for arch in arm64 x86_64; do
    triple=${arch/arm64/aarch64}-apple-darwin
    rustup target add "$triple"
    cargo build --release --locked -p glance-helper -p glance-helper-desktop --target "$triple"
    rust+=("target/$triple/release/glance-helper")
    window+=("target/$triple/release/glance-window")
    swiftc -O -swift-version 5 -parse-as-library -target "$arch-apple-macos13.0" \
        mac/GlanceHelper.swift -o "$work/GlanceHelper-$arch"
    swift+=("$work/GlanceHelper-$arch")
done
lipo -create "${rust[@]}" -output "$app/Contents/MacOS/glance-helper"
lipo -create "${window[@]}" -output "$app/Contents/MacOS/glance-window"
lipo -create "${swift[@]}" -output "$app/Contents/MacOS/GlanceHelper"

for size in 16 32 128 256 512; do
    sips -z $size $size mac/icon.png --out "$work/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) mac/icon.png \
        --out "$work/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/AppIcon.iconset" -o "$app/Contents/Resources/AppIcon.icns"
sed "s/@VERSION@/$version/" mac/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp LICENSE scripts/claude-usage-tap.sh "$app/Contents/Resources/"

codesign --force --sign - "$app/Contents/MacOS/glance-helper"
codesign --force --sign - "$app/Contents/MacOS/glance-window"
codesign --force --sign - "$app"
codesign --verify --strict --deep "$app"

ln -s /Applications "$work/image/Applications"
hdiutil create -volname "Glance Helper" -srcfolder "$work/image" -fs HFS+ -format UDZO -ov \
    dist/glance-helper-macos.dmg
