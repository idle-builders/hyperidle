#!/usr/bin/env bash
set -euo pipefail

# STAGE step of the release pipeline (local, macOS).
#
# Builds, signs, and notarizes the app, then stages the DMG and auto-update assets
# on a draft GitHub release. CD publishes the assets on merge and updates Homebrew.
#
# It also bumps the version (root + desktop + chart appVersion) and writes
# applications/desktop/release-manifest.json (sha256) so the PR *carries proof* the
# artifact was staged. The PR's Release Guard check fails if the version is
# bumped without a matching staged DMG.
#
# This script does NOT commit, tag, push, or publish. Workflow:
#   1. ./applications/desktop/__scripts__/release.sh <version>
#   2. git add -A && git commit && open a PR
#   3. merge to main → CD publishes the release + deploys the backend
#
# Prerequisites:
#   - Developer ID Application certificate in your keychain
#   - APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD, APPLE_TEAM_ID in .env or environment
#   - gh CLI authenticated with write access to idle-builders/hyperidle
#
# Usage: ./__scripts__/release.sh <version>   (e.g. 0.5.0, or 1.0.0-rc.1 for a pre-release)
#
# A pre-release (X.Y.Z-rc.N) is staged and published as a GitHub pre-release: its DMG can be
# downloaded from that release, but it is never marked Latest, never sent to Homebrew and
# never deployed to the shared cluster.

VERSION="${1:-}"
if [ -z "$VERSION" ]; then
  echo "Usage: $0 <version>   (e.g. $0 0.5.0)"
  exit 1
fi
if ! printf '%s' "$VERSION" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$'; then
  echo "Error: version must be X.Y.Z or X.Y.Z-rc.N (got '$VERSION')"
  exit 1
fi
PRERELEASE_FLAG=""
case "$VERSION" in *-*) PRERELEASE_FLAG="--prerelease" ;; esac

REPO_ROOT="$(git rev-parse --show-toplevel)"
DESKTOP_DIR="$REPO_ROOT/applications/desktop"
REPO="idle-builders/hyperidle"
TAG="v$VERSION"
DMG_NAME="HyperIdle-${VERSION}-arm64.dmg"
DMG="$DESKTOP_DIR/release/$DMG_NAME"
ZIP="$DESKTOP_DIR/release/HyperIdle-${VERSION}-arm64.zip"
UPDATE_METADATA="$DESKTOP_DIR/release/latest-mac.yml"
ASSETS=("$DMG" "$ZIP" "$ZIP.blockmap" "$UPDATE_METADATA")
MANIFEST="$DESKTOP_DIR/release-manifest.json"

# Load .env for Apple credentials
if [ -f "$REPO_ROOT/.env" ]; then
  set -a; source "$REPO_ROOT/.env"; set +a
fi

for var in APPLE_ID APPLE_APP_SPECIFIC_PASSWORD APPLE_TEAM_ID; do
  if [ -z "${!var:-}" ]; then
    echo "Error: $var is not set. Add it to .env or export it."
    exit 1
  fi
done

if ! gh auth status &>/dev/null; then
  echo "Error: gh CLI not authenticated. Run 'gh auth login'."
  exit 1
fi

echo "==> Staging HyperIdle $TAG"

# 1. Bump version everywhere it must move together (root is source of truth).
echo "==> Setting version to $VERSION (root + desktop + chart appVersion)"
node -e "
  const fs = require('fs');
  for (const p of ['$REPO_ROOT/package.json', '$DESKTOP_DIR/package.json']) {
    const pkg = JSON.parse(fs.readFileSync(p, 'utf-8'));
    pkg.version = '$VERSION';
    fs.writeFileSync(p, JSON.stringify(pkg, null, '\t') + '\n');
  }
"
# deploy/chart/Chart.yaml appVersion (string match — keep chart 'version' untouched)
perl -0pi -e "s/^appVersion:.*\$/appVersion: \"$VERSION\"/m" "$REPO_ROOT/deploy/chart/Chart.yaml"

# 2. Build web SPA + bundle desktop + build/sign/notarize the app.
echo "==> Building web SPA"
npm run -w @hyperidle/core-ui build

# @lore: .env NODE_ENV=development — forces import.meta.env.DEV true and ships ws://localhost in a release; hard-fail
echo "==> Verifying the web bundle never hardcodes the dev websocket address"
WEB_BUNDLE_DIR="$REPO_ROOT/layers/core-ui/dist/assets"
WEB_BUNDLE_JS=("$WEB_BUNDLE_DIR"/index-*.js)
if [ ! -e "${WEB_BUNDLE_JS[0]}" ]; then
  echo "Error: no built bundle found at $WEB_BUNDLE_DIR/index-*.js — cannot verify the ws address."
  exit 1
fi
if grep -l "ws://localhost" "${WEB_BUNDLE_JS[@]}" >/dev/null 2>&1; then
  echo "Error: the built web bundle hardcodes ws://localhost — a released app would never receive live updates."
  echo "See layers/core-ui/src/live.ts: the socket address must come from the page's own host."
  exit 1
fi

if grep -l "hyperidle-dev-local" "${WEB_BUNDLE_JS[@]}" >/dev/null 2>&1; then
  echo "Error: the built web bundle hardcodes the dev API key fallback (hyperidle-dev-local) — this build ran in dev mode."
  echo "See layers/core-ui/src/services/api-fetch.ts."
  exit 1
fi

echo "==> Bundling desktop (esbuild → dist/main.cjs)"
npx tsx applications/desktop/__scripts__/bundle.ts
echo "==> Building the speech helper"
bash "$DESKTOP_DIR/__scripts__/build-speech-helper.sh"
echo "==> Building, signing, and notarizing release artifacts (this takes several minutes)"
cd "$DESKTOP_DIR"
npx electron-builder --config electron-builder.yml --mac dmg zip --arm64 --publish never
cd "$REPO_ROOT"

for asset in "${ASSETS[@]}"; do
  if [ ! -s "$asset" ]; then
    echo "Error: release artifact missing or empty: $asset"
    exit 1
  fi
done
echo "==> DMG built: $(du -sh "$DMG" | cut -f1)"

# 3. sha256 + manifest (the PR carries this as proof of the staged artifact).
SHA256="$(shasum -a 256 "$DMG" | cut -d' ' -f1)"
node -e "
  const fs = require('fs');
  fs.writeFileSync('$MANIFEST', JSON.stringify({
    version: '$VERSION',
    arch: 'arm64',
    dmgName: '$DMG_NAME',
    sha256: '$SHA256',
  }, null, '\t') + '\n');
"
echo "==> Wrote $MANIFEST (sha256 $SHA256)"

# 4. Upload the installer and auto-update assets to the draft release.
#    Drafts do not create the git tag — that happens when CD publishes.
echo "==> Uploading installer and auto-update assets to DRAFT release $TAG on $REPO"
if gh release view "$TAG" --repo "$REPO" &>/dev/null; then
  gh release upload "$TAG" "${ASSETS[@]}" --clobber --repo "$REPO"
else
  gh release create "$TAG" "${ASSETS[@]}" \
    --repo "$REPO" \
    --draft $PRERELEASE_FLAG \
    --title "HyperIdle $TAG" \
    --notes "Desktop release $TAG (arm64). Published automatically when the version-bump PR merges to main."
fi

echo ""
echo "Staged $TAG. Next:"
echo "  1. git add -A && git commit -m \"release: HyperIdle $TAG\""
echo "  2. open a PR to main (Release Guard will verify the staged DMG)"
echo "  3. merge → CD publishes the release (→ Homebrew) and deploys the backend"
