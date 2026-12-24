#!/bin/bash
# Build and notarize a fresh pre-alpha DMG.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${SIGN_IDENTITY:?}" "${APPLE_TEAM_ID:?}" "${APPLE_ID:?}" "${APPLE_APP_SPECIFIC_PASSWORD:?}"
export -n APPLE_APP_SPECIFIC_PASSWORD
notarize(){
    # In an interactive shell notarytool prompts on the controlling terminal.
    printf '%s\n' "$APPLE_APP_SPECIFIC_PASSWORD" | xcrun notarytool submit "$1" \
        --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --no-progress --wait
    xcrun stapler staple "${2:-$1}"
    xcrun stapler validate "${2:-$1}"
}
out=${1:?Pass a new absolute output folder}
[[ $out == /* ]] || exit 1
mkdir "$out"
work=$(mktemp -d "$out/build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
APP_OUTPUT_DIR="$work" tools/app-mac/build.sh "${2:?Pass an absolute PostgreSQL runtime directory}"
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release --locked -p hyperidle --features distribution
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
mkdir "$work/volume"
app="$work/volume/HyperIdle Native.app"
mv "$work/HyperIdle Development.app" "$app"
contents="$app/Contents"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/hyperidle" "$contents/MacOS/hyperidle"
plutil -replace CFBundleIdentifier -string com.hyperidle.native "$contents/Info.plist"
plutil -replace CFBundleName -string 'HyperIdle Native' "$contents/Info.plist"
sign=(codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY")
for item in "$contents"/Resources/postgres/{lib/*.dylib,bin/*} "$contents"/MacOS/*; do
    case "${item##*/}" in
        hyperidle-native|speech-helper) "${sign[@]}" --entitlements tools/app-mac/audio.plist "$item" ;;
        *) "${sign[@]}" "$item" ;;
    esac
done
"${sign[@]}" --entitlements tools/app-mac/audio.plist "$app"
codesign --verify --deep --strict "$app"
tools/app-mac/test.sh "$app" "HyperIdle Native"
ditto -c -k --keepParent "$app" "$work/application.zip"
notarize "$work/application.zip" "$app"
spctl --assess --type execute --verbose "$app"
ln -s /Applications "$work/volume/Applications"
dmg="HyperIdle-Native-$(uname -m).dmg"
hdiutil create -quiet -fs HFS+ -format UDZO -volname 'HyperIdle Native' -srcfolder "$work/volume" "$work/$dmg"
"${sign[@]}" "$work/$dmg"
notarize "$work/$dmg"
hdiutil verify "$work/$dmg"
spctl --assess --type open --context context:primary-signature --verbose "$work/$dmg"
mv "$work/$dmg" "$out/"
(cd "$out" && shasum -a 256 "$dmg" > SHA256SUMS)
