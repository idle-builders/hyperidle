#!/usr/bin/env bash
set -euo pipefail

# Compile the speech helper the record button runs (native/speech/main.swift). Needs a Mac with
# Swift; called by build-local.sh and release.sh before electron-builder packs it as
# Resources/speech-helper. Linux CI never packs the app, so it never needs this.

DESKTOP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$DESKTOP_DIR/native/speech/build"
mkdir -p "$OUT_DIR"
BUILD_DIR=$(mktemp -d)
trap 'rm -rf "$BUILD_DIR"' EXIT
for arch in arm64 x86_64; do
  swiftc -O -swift-version 5 -target "$arch-apple-macos13.0" \
    "$DESKTOP_DIR/native/speech/main.swift" \
    -o "$BUILD_DIR/speech-helper-$arch"
done
lipo -create "$BUILD_DIR/speech-helper-arm64" "$BUILD_DIR/speech-helper-x86_64" \
  -output "$OUT_DIR/speech-helper"
echo "Built $OUT_DIR/speech-helper"
