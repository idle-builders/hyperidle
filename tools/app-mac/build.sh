#!/bin/bash
# Apple silicon only. Ad hoc signing is for local development: macOS then asks for the Keychain after
# joining a workspace, and again after every build. SIGN_IDENTITY names a certificate that ends that.
set -euo pipefail
cd "$(dirname "$0")/../.."
export MACOSX_DEPLOYMENT_TARGET=14.0
. tools/app-mac/common.sh
pg=${1:?Pass an absolute PostgreSQL runtime directory}
[[ $pg = /* && -x $pg/bin/postgres && -x $pg/bin/initdb && -x $pg/bin/pg_ctl && -f $pg/lib/libpq.5.dylib ]] || { echo "Invalid PostgreSQL runtime" >&2; exit 1; }
cargo build --locked --release -p hyperidle -p hyperidle-host -p hyperidle-server -p hyperidle-runner -p hyperidle-native -p hyperidle-menu
out=${CARGO_TARGET_DIR:-target}
app="${APP_OUTPUT_DIR:-$out}/HyperIdle Development.app"
[[ ! -e $app && ! -L $app ]] || { echo "Choose an empty target or move $app first" >&2; exit 1; }
temp=$(mktemp -d "$out/mac.XXXXXXXX")
trap 'rm -rf "$temp"' EXIT
contents="$temp/HyperIdle Development.app/Contents"
bin="$contents/MacOS"
resources="$contents/Resources"
mkdir -p "$bin" "$resources"
cp tools/app-mac/Info.plist "$contents/"
mkdir -p "$contents/Library/LaunchAgents"
cp tools/app-mac/login.plist "$contents/Library/LaunchAgents/"
for program in hyperidle hyperidle-{native,host,server,runner}; do
    install -m 755 "$out/release/$program" "$bin/"
done
swiftc -O -swift-version 5 -target arm64-apple-macos14.0 applications/native/speech/main.swift -o "$bin/speech-helper"
cp tools/app-mac/icon.icns "$resources/"
# The menu bar icon is an app of its own, or macOS would take it for HyperIdle itself.
menu="$contents/Helpers/HyperIdle Menu.app"
mkdir -p "$menu/Contents/MacOS" "$menu/Contents/Resources"
cp tools/app-mac/menu/Info.plist "$menu/Contents/"
cp tools/app-mac/menu/TrayIconTemplate*.png "$menu/Contents/Resources/"
version=$(app_version)
for plist in "$contents/Info.plist" "$menu/Contents/Info.plist"; do
    plutil -replace CFBundleShortVersionString -string "$version" "$plist"
    plutil -replace CFBundleVersion -string "$version" "$plist"
done
install -m 755 "$out/release/hyperidle-menu" "$menu/Contents/MacOS/"
cp -RH "$pg" "$resources/postgres"
# Never sign through a link into the source runtime.
links=$(find "$resources/postgres" -type l -print)
[[ -z $links ]] || { echo "PostgreSQL runtime contains symbolic links: $links" >&2; exit 1; }
cp -R plugins "$resources/"
for journal in framework/*/drizzle/meta/_journal.json; do
    [[ -f $journal ]] || { echo "Missing migration journal" >&2; exit 1; }
    dir=${journal%/meta/*}
    mkdir -p "$resources/$dir/meta"
    cp "$journal" "$resources/$journal"
    cp "$dir"/*.sql "$resources/$dir/"
done
for item in "$bin"/* "$resources"/postgres/bin/* "$resources"/postgres/lib/*.dylib; do
    codesign --force --sign "${SIGN_IDENTITY:--}" "$item"
done
# Signed as the app: the window and the host share the saved sign-in without macOS asking, and the
# runner and host may post notifications.
for program in "$bin"/hyperidle-{native,host,runner}; do
    codesign --force --sign "${SIGN_IDENTITY:--}" --identifier com.hyperidle.native.development "$program"
done
codesign --force --sign "${SIGN_IDENTITY:--}" "$menu"
codesign --force --sign "${SIGN_IDENTITY:--}" "$temp/HyperIdle Development.app"
codesign --verify --deep --strict "$temp/HyperIdle Development.app"
mv "$temp/HyperIdle Development.app" "$app"
echo "$app"
