#!/bin/bash
# Stages a release of the version in Cargo.toml: runs every test, builds, signs, notarizes and
# checks the DMG and ZIP for Apple silicon and puts them on a draft GitHub release. Publishing the
# draft is yours.
#
# Usage: tools/app-mac/release.sh
#        tools/app-mac/release.sh --dry-run <new folder>
#
# A release needs SIGN_IDENTITY (a Developer ID Application identity), NOTARY_PROFILE (a profile
# saved with `xcrun notarytool store-credentials`) and gh signed in. The dry run signs ad hoc and
# calls neither Apple nor GitHub. PG_RUNTIME=<folder> lets it use a PostgreSQL runtime built before.
set -euo pipefail
cd "$(dirname "$0")/../.."
. tools/app-mac/common.sh
repo=idle-builders/hyperidle
version=$(app_version)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] ||
    { echo "Error: the version in Cargo.toml must be X.Y.Z or X.Y.Z-rc.N (it is '$version')" >&2; exit 1; }
tag=v$version
die(){ echo "Error: $*" >&2; exit 1; }
check_source(){
    local changes refs releases
    changes=$(git status --porcelain) || die "Could not check the working tree"
    [[ -z $changes && $(git rev-parse HEAD) == "$commit" ]] || die "Commit changed or working tree dirty"
    refs=$(git ls-remote --tags "https://github.com/$repo.git" "refs/tags/$tag") || die "Could not check $tag"
    [[ -z $refs ]] || die "$tag is taken. Raise the version in Cargo.toml"
    releases=$(gh api --paginate "repos/$repo/releases" --jq '.[].tag_name') || die "Could not check existing releases"
    if grep -Fxq "$tag" <<<"$releases"; then die "A release or draft for $tag already exists. Check it on GitHub."; fi
}

dry=
if [[ ${1:-} == --dry-run ]]; then
    [[ $# == 2 ]] || die "Pass one new output folder"
    dry=1
    out=${2:?Pass a new folder for the files}
    sign=(codesign --force --sign -)
else
    [[ $# == 0 ]] || die "Usage: $0 [--dry-run <new folder>]"
    : "${SIGN_IDENTITY:?Set a Developer ID Application identity}" "${NOTARY_PROFILE:?Set a notary profile}"
    gh auth status &>/dev/null || { echo "Error: gh CLI not authenticated. Run 'gh auth login'." >&2; exit 1; }
    # The release is tagged at this commit, so what is built must be exactly it.
    commit=$(git rev-parse HEAD)
    check_source
    gh api "repos/$repo/commits/$commit" --silent || die "Could not find this commit on GitHub. Push it first."
    out=${CARGO_TARGET_DIR:-target}/release-files/$tag
    sign=(codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY")
fi
mkdir -p "$(dirname "$out")"
mkdir "$out"
out=$(cd "$out" && pwd -P)
work=$(mktemp -d "$out/work.XXXXXXXX")
trap 'rm -rf "$work"; rmdir "$out" 2>/dev/null || :' EXIT

notarize(){
    if [[ -n $dry ]]; then
        echo "Dry run: not sent to Apple: ${1##*/}"
        return 0
    fi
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

if [[ -n ${PG_RUNTIME:-} ]]; then
    pg=$PG_RUNTIME
else
    pg=$work/postgres
    tools/postgres-mac/build.sh "$pg"
fi

# Nothing else runs all of these, and GitHub checks no merge.
echo "==> Running every test"
(
    # With a server named, db-tests.sh would not use the PostgreSQL of this release.
    unset HYPERIDLE_TEST_PG
    HYPERIDLE_PG_BIN=$(cd "$pg/bin" && pwd -P)
    export HYPERIDLE_PG_BIN
    tools/check.sh release
    tools/db-tests.sh hyperidle-storage --lib backup:: -- --ignored
    export HYPERIDLE_BIN_DIR="$PWD/target/debug" HYPERIDLE_RESOURCES="$PWD"
    tools/db-tests.sh hyperidle-host --lib --test local -- --ignored
)

echo "==> Building the app"
# Rust panic locations can include the releasing Mac's home directory.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~"
APP_OUTPUT_DIR="$work" tools/app-mac/build.sh "$pg"
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release --locked -p hyperidle --features distribution
app="$work/$name.app"
mv "$work/HyperIdle Development.app" "$app"
contents="$app/Contents"
menu="$contents/Helpers/HyperIdle Menu.app"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/hyperidle" "$contents/MacOS/hyperidle"
plutil -replace CFBundleIdentifier -string "$id" "$contents/Info.plist"
plutil -replace CFBundleDisplayName -string "$name" "$contents/Info.plist"
plutil -replace Label -string "$id.login" "$contents/Library/LaunchAgents/login.plist"
plutil -replace CFBundleIdentifier -string "$id.menu" "$menu/Contents/Info.plist"

# The app goes out without symbols. They stay on this Mac, to read crash reports with.
mkdir "$work/symbols"
for item in "$contents"/MacOS/hyperidle* "$menu"/Contents/MacOS/*; do
    dsymutil "$item" -o "$work/symbols/${item##*/}.dSYM"
    strip "$item"
done

echo "==> Signing"
for item in "$contents"/Resources/postgres/{lib/*.dylib,bin/*} "$contents"/MacOS/*; do
    case "${item##*/}" in
        speech-helper) "${sign[@]}" --entitlements tools/app-mac/audio.plist "$item" ;;
        # Signed as the app: the window and the host share the saved sign-in without macOS asking,
        # and the runner and host may post notifications.
        hyperidle-native) "${sign[@]}" --identifier "$id" --entitlements tools/app-mac/audio.plist "$item" ;;
        hyperidle-host|hyperidle-runner) "${sign[@]}" --identifier "$id" "$item" ;;
        *) "${sign[@]}" "$item" ;;
    esac
done
"${sign[@]}" "$menu"
"${sign[@]}" --entitlements tools/app-mac/audio.plist "$app"
codesign --verify --deep --strict "$app"
tools/app-mac/test.sh "$app" "$name"

ditto -c -k --keepParent "$app" "$work/application.zip"
notarize "$work/application.zip" "$app"
[[ -n $dry ]] || spctl --assess --type execute --verbose "$app"
zip="$work/HyperIdle-$version-arm64.zip"
dmg="$work/HyperIdle-$version-arm64.dmg"
# Made now, so that it carries the stapled ticket.
ditto -c -k --keepParent "$app" "$zip"
tools/app-mac/dmg/make.sh "$app" "$name $version-arm64" "$dmg" "$work"
"${sign[@]}" "$dmg"
notarize "$dmg"
hdiutil verify -quiet "$dmg"
[[ -n $dry ]] || spctl --assess --type open --context context:primary-signature --verbose "$dmg"
codesign --verify "$dmg"

echo "==> Testing the app in both files"
ditto -x -k "$zip" "$work/unpacked"
tools/app-mac/test.sh "$work/unpacked/$name.app" "$name"
(
    mount=$work/opened
    mkdir "$mount"
    trap 'hdiutil detach -quiet "$mount" || hdiutil detach -force "$mount"' EXIT
    hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$mount" "$dmg"
    tools/app-mac/test.sh "$mount/$name.app" "$name"
)

# The file the app looks for updates in. The old app reads latest-mac.yml and is not offered this.
feed=$work/native-mac.json
printf '{\n\t"version": "%s",\n\t"zipName": "%s",\n\t"size": %s,\n\t"sha512": "%s"\n}\n' \
    "$version" "${zip##*/}" "$(stat -f %z "$zip")" "$(shasum -a 512 "$zip" | cut -d' ' -f1)" > "$feed"

if [[ -n $dry ]]; then
    mv "$dmg" "$zip" "$feed" "$work/symbols" "$out/"
    echo "Dry run of $tag done. Nothing was sent anywhere. The files are in $out."
    exit 0
fi

# A draft does not make the git tag: that happens when the release is published.
prerelease=
[[ $version != *-* ]] || prerelease=--prerelease
check_source
gh release create "$tag" "$dmg" "$zip" "$feed" --repo "$repo" --draft $prerelease \
    --target "$commit" --title "HyperIdle $tag" --notes "HyperIdle $version for Apple silicon Macs with macOS 14 or later." ||
    die "Staging failed. Check GitHub for an incomplete draft of $tag before retrying."
mv "$dmg" "$zip" "$feed" "$work/symbols" "$out/"
echo "Staged $tag as a draft. Try the DMG in $out, then publish it:"
echo "  gh release edit $tag --repo $repo --draft=false"
