#!/usr/bin/env bash
# Builds "Wii Disc Drawer.app" into ./build: the Rust core (scripts/build-rust.sh) and the SwiftUI
# app on top of it. Ad-hoc signed by default, so it runs without a developer certificate.
#
#   SIGN_IDENTITY   the code signing identity, such as "Developer ID Application: Name (TEAMID)" from a
#                   keychain in the search list. Then the app is signed with the hardened runtime and a
#                   secure timestamp, as notarization requires. Default "-": an ad-hoc signature.
#   VERSION=1.2.0   sets the version shown in Finder and About (default: the one in Resources/Info.plist)
#   UNIVERSAL=1     builds for Apple Silicon and Intel in one app (used for releases)
set -euo pipefail

cd "$(dirname "$0")"

info="Resources/Info.plist"

UNIVERSAL="${UNIVERSAL:-0}" scripts/build-rust.sh

arch_flags=()
if [ "${UNIVERSAL:-0}" = "1" ]; then
    arch_flags=(--arch arm64 --arch x86_64)
fi

swift build -c release --product WiiDiscDrawer ${arch_flags[@]+"${arch_flags[@]}"}
bin_path="$(swift build -c release --product WiiDiscDrawer ${arch_flags[@]+"${arch_flags[@]}"} --show-bin-path)"
binary="$bin_path/WiiDiscDrawer"

app="build/Wii Disc Drawer.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/WiiDiscDrawer"
# Resource bundles SwiftPM made for the targets (translations and other resources), if any.
for bundle in "$bin_path"/*.bundle; do
    [ -d "$bundle" ] || continue
    ditto "$bundle" "$app/Contents/Resources/$(basename "$bundle")"
done
cp "$info" "$app/Contents/Info.plist"
cp Resources/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"

if [ -n "${VERSION:-}" ]; then
    plutil -replace CFBundleShortVersionString -string "$VERSION" "$app/Contents/Info.plist"
    plutil -replace CFBundleVersion -string "$VERSION" "$app/Contents/Info.plist"
fi
version="$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")"

# The Rust core is linked in statically, so the app is one binary: signing the app signs it all.
identity="${SIGN_IDENTITY:--}"
sign_flags=(--force --sign "$identity")
if [ "$identity" != "-" ]; then
    sign_flags+=(--options runtime --timestamp)
fi
codesign "${sign_flags[@]}" "$app"
codesign --verify --deep --strict "$app"
if [ "$identity" = "-" ]; then
    echo "Built $app ($version, $(lipo -archs "$app/Contents/MacOS/WiiDiscDrawer")), ad-hoc signed"
else
    echo "Built $app ($version, $(lipo -archs "$app/Contents/MacOS/WiiDiscDrawer")), signed by $identity"
fi
