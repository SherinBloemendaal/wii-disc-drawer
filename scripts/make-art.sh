#!/usr/bin/env bash
# Turns the drawing in art/ into the files the app, the README and the website use:
#   Resources/AppIcon.icns   app icon
#   assets/icon-256.png      icon for the README and the website
#
# Run it after changing the SVG and commit the results; builds do not need rsvg-convert.
# Needs rsvg-convert (brew install librsvg).
set -euo pipefail

cd "$(dirname "$0")/.."

command -v rsvg-convert >/dev/null || { echo "make-art: install rsvg-convert with: brew install librsvg" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

iconset="$work/AppIcon.iconset"
mkdir -p "$iconset" Resources assets
for size in 16 32 128 256 512; do
    rsvg-convert -w "$size" -h "$size" art/AppIcon.svg -o "$iconset/icon_${size}x${size}.png"
    rsvg-convert -w $((size * 2)) -h $((size * 2)) art/AppIcon.svg -o "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$iconset" -o Resources/AppIcon.icns
rsvg-convert -w 256 -h 256 art/AppIcon.svg -o assets/icon-256.png

echo "Wrote Resources/AppIcon.icns and assets/icon-256.png"
