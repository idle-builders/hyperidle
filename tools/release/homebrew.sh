#!/bin/bash
# Sends a published stable release to the Homebrew tap, whose update-cask workflow writes it into
# the cask. A pre-release never reaches Homebrew.
#
# Usage: GH_TOKEN=… TAP_TOKEN=… PRERELEASE=true|false tools/release/homebrew.sh v<version>
set -euo pipefail
tag=${1:?Pass the release tag}
version=${tag#v}
if [[ $version == *-* || ${PRERELEASE:?} == true ]]; then
    echo "$tag is a pre-release: not sent to Homebrew"
    exit 0
fi
[[ $version =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]] || { echo "Expected a stable version" >&2; exit 1; }
sum=$(gh api "repos/idle-builders/hyperidle/releases/tags/$tag" |
    jq -er --arg dmg "HyperIdle-$version-arm64.dmg" '
        .assets[] | select(.name == $dmg and .state == "uploaded" and .size > 0)
        | .digest | capture("^sha256:(?<sum>[a-f0-9]{64})$").sum')
GH_TOKEN=${TAP_TOKEN:?} gh api repos/idle-builders/homebrew-tap/dispatches -f event_type=update-cask \
    -f "client_payload[version]=$version" -f "client_payload[arm64_sha256]=$sum"
