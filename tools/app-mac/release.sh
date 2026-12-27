#!/bin/bash
# Build and notarize a fresh pre-alpha DMG.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${SIGN_IDENTITY:?}" "${NOTARY_PROFILE:?}"
notarize(){
    local response status id rc=0
    response=$(xcrun notarytool submit "$1" --keychain-profile "$NOTARY_PROFILE" \
        --output-format json --no-progress --wait) || rc=$?
    status=$(plutil -extract status raw - <<<"$response" 2>/dev/null) || status=
    if [[ $rc -ne 0 || $status != Accepted ]]; then
        echo "Notarization status: ${status:-unknown} (exit $rc)" >&2
        if [[ -n $response ]]; then printf '%s\n' "$response" >&2; fi
        id=$(plutil -extract id raw - <<<"$response" 2>/dev/null) || id=
        if [[ -n $id ]]; then
            xcrun notarytool log "$id" --keychain-profile "$NOTARY_PROFILE" >&2 || :
        fi
        return 1
    fi
    xcrun stapler staple "${2:-$1}"
    xcrun stapler validate "${2:-$1}"
}
out=${1:?Pass a new absolute output folder}
pg=${2:?Pass an absolute PostgreSQL runtime directory}
[[ $out == /* ]] || exit 1
mkdir "$out"
cleanup(){
    if [[ -n ${work:-} ]]; then rm -rf "$work"; fi
    rmdir "$out" 2>/dev/null || :
}
work=
trap cleanup EXIT
work=$(mktemp -d "$out/build.XXXXXXXX")
APP_OUTPUT_DIR="$work" tools/app-mac/build.sh "$pg"
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release --locked -p hyperidle --features distribution
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
mkdir "$work/volume"
app="$work/volume/HyperIdle Native.app"
mv "$work/HyperIdle Development.app" "$app"
contents="$app/Contents"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/hyperidle" "$contents/MacOS/hyperidle"
plutil -replace CFBundleIdentifier -string com.hyperidle.native "$contents/Info.plist"
plutil -replace Label -string com.hyperidle.native.login "$contents/Library/LaunchAgents/login.plist"
plutil -replace CFBundleDisplayName -string 'HyperIdle Native' "$contents/Info.plist"
menu="$contents/Helpers/HyperIdle Menu.app"
plutil -replace CFBundleIdentifier -string com.hyperidle.native.menu "$menu/Contents/Info.plist"
sign=(codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY")
for item in "$contents"/Resources/postgres/{lib/*.dylib,bin/*} "$contents"/MacOS/*; do
    case "${item##*/}" in
        hyperidle-native|speech-helper) "${sign[@]}" --entitlements tools/app-mac/audio.plist "$item" ;;
        # macOS lets the runner and host post notifications only when they are signed as the app.
        hyperidle-host|hyperidle-runner) "${sign[@]}" --identifier com.hyperidle.native "$item" ;;
        *) "${sign[@]}" "$item" ;;
    esac
done
"${sign[@]}" "$menu"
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
(cd "$work" && shasum -a 256 "$dmg" > SHA256SUMS)
mv "$work/$dmg" "$work/SHA256SUMS" "$out/"
