#!/usr/bin/env bash
# Builds the Rust core for the Mac app: crates/drawer-ffi as a static library in
# build/rust/libdrawer_ffi.a, where Package.swift looks for it.
#
#   UNIVERSAL=1   builds for Apple Silicon and Intel and joins them into one library
#                 (needs: rustup target add aarch64-apple-darwin x86_64-apple-darwin)
#   PROFILE=dev   a debug build (default: release)
set -euo pipefail

cd "$(dirname "$0")/.."

profile="${PROFILE:-release}"
dir="release"
[ "$profile" = "release" ] || dir="debug"
out="build/rust"
mkdir -p "$out"

# The app runs on macOS 26, so the library may use what that has.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-26.0}"

if [ "${UNIVERSAL:-0}" = "1" ]; then
    libs=()
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --locked --profile "$profile" -p drawer-ffi --target "$target"
        libs+=("target/$target/$dir/libdrawer_ffi.a")
    done
    lipo -create "${libs[@]}" -output "$out/libdrawer_ffi.a"
else
    cargo build --locked --profile "$profile" -p drawer-ffi
    cp "target/$dir/libdrawer_ffi.a" "$out/libdrawer_ffi.a"
fi

echo "Built $out/libdrawer_ffi.a ($(lipo -archs "$out/libdrawer_ffi.a"))"
