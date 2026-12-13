# Releases

## Release pipeline (unified)

One version bump releases the desktop app on merge. GitHub Releases gets notarized DMGs for Apple Silicon and Intel. Stable releases also update Homebrew (`release.yml` → `desktop-release.yml`). The shared backend's deployment repository pins its version (see [shared-backend.md](./shared-backend.md)).

Build, sign, and notarize both DMGs locally on a Mac. CI publishes them and updates Homebrew on merge.

### Version source of truth

The root `package.json` `version` is canonical. Two derived sources must match it (enforced inline in `.github/workflows/release-guard.yml`):

| Source | Why it must match |
|---|---|
| `applications/desktop/package.json` | electron-builder names the DMGs `HyperIdle-<version>-arm64.dmg` / `HyperIdle-<version>-x64.dmg` |
| `deploy/chart/Chart.yaml` `appVersion` | the deployed backend reports this version |

`applications/desktop/__scripts__/release.sh` bumps all three together.

### Flow

```
LOCAL (Mac)                          PR                         MERGE → CI (CD)
───────────                          ──                         ───────────────
release.sh <version>                 version bump (×3)
  bump root+desktop+chart            release-manifest.json
  build+sign+notarize DMGs   ─────►  (sha256 of each DMG) ─────►
  upload DMGs to DRAFT                                          release.yml:
    release v<version> (hidden)      Release Guard check:         publish the draft release
                                       version bumped ⇒           → release: published
  write release-manifest.json          both staged DMGs must     desktop-release.yml:
                                       match their checksums      dispatch → homebrew-tap cask
                                       else the PR is RED
```

The Release Guard also runs `test:full` and `test:integration:service` on version-bump PRs. The e2e suite needs a signed-in agent program, so it runs locally as part of `npm run verify:release`.

### Cutting a release

```bash
# 1. Build and notarize both DMGs, then upload them to a draft release
./applications/desktop/__scripts__/release.sh <version>

# 2. Commit what it changed and open a PR
git add -A && git commit -m "release: HyperIdle v<version>"
gh pr create --base main --fill

# 3. Merge once green. CD does the rest:
#    desktop → public release + Homebrew.
```

### Pre-releases

A version with an `-rc.N` suffix (for example `1.0.0-rc.1`) is a pre-release, for testing. Cut it the same way: `release.sh 1.0.0-rc.1`, PR, merge. On merge it is:

- published as a GitHub **pre-release**, never marked Latest;
- downloadable from this repo's releases page, like any public release;
- **not** sent to Homebrew, so `brew` users stay on the last full release.

`release.sh` accepts only `X.Y.Z` or `X.Y.Z-rc.N`.

**Installing a pre-release.** Choose the DMG for your Mac and drag HyperIdle to Applications.

```bash
# Apple Silicon (arm64):
V=1.0.0-rc.1; curl -fL -o "/tmp/HyperIdle-$V.dmg" "https://github.com/idle-builders/hyperidle/releases/download/v$V/HyperIdle-$V-arm64.dmg" && open "/tmp/HyperIdle-$V.dmg"
# Intel (x64):
V=1.0.0-rc.1; curl -fL -o "/tmp/HyperIdle-$V.dmg" "https://github.com/idle-builders/hyperidle/releases/download/v$V/HyperIdle-$V-x64.dmg" && open "/tmp/HyperIdle-$V.dmg"
```

All pre-releases are listed at <https://github.com/idle-builders/hyperidle/releases>. A pre-release replaces a `brew`-installed app in Applications and uses the same data folder; its database changes carry the data forward, and an older full release may not open that data again. To go back to the Homebrew build, run `brew reinstall --cask hyperidle`.

### Why this shape

- **Notarization stays local.** Apple signing needs the Developer ID cert in the keychain; those creds stay off CI.
- **Checksums travel with the PR.** The draft release holds the DMGs. The PR carries each DMG's name and SHA-256. Release Guard requires both staged files to match.

### Workflows

| Workflow | Trigger | Does |
|---|---|---|
| `release-guard.yml` | PR to main | Require both staged DMGs and matching checksums on a version bump. Run `test:full` and `test:integration:service`. |
| `release.yml` | push to main (version bump) | Publish the staged draft release (as a pre-release for `-rc.N`) → emits `release: published`. |
| `desktop-release.yml` | `release: published` or called by `release.yml` | Checksum both DMGs and send the cask update to `homebrew-tap` for stable releases. |

### Provisioning / secrets (one-time)

- Desktop: `HOMEBREW_TAP_TOKEN` (dispatch to `homebrew-tap`). Apple creds (`APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`) stay **local** in `.env`.
