# Manual checks for the first releases

These need the real certificate, a second Mac or the live GitHub. How to make a release: [Cut a release](../../tools/app-mac/README.md#cut-a-release).

- Run `tools/app-mac/release.sh` for 0.1.0-rc.1 with `SIGN_IDENTITY` and `NOTARY_PROFILE`, expect Apple to accept the app and the DMG, `spctl` to pass, and a draft release with the DMG, the ZIP and `native-mac.json`.
- Publish the draft, expect the run of `release.yml` to say the pre-release is not sent to Homebrew, and to push `ghcr.io/idle-builders/hyperidle-server:0.1.0-rc.1` without moving `latest`.
- On both Macs, download the rc.1 DMG, drag the app to Applications and create a workspace. Expect a working first start with only the usual download warning.
- Let an agent finish or fail on the second Mac, expect the notification to say HyperIdle's name and icon.
- Before publishing rc.2, keep rc.1 in the Dock and turn on **Start at login** with a workspace running on the second Mac. Expect macOS to show the login item as enabled.
- Sign and publish 0.1.0-rc.2, start rc.1 on the first Mac and wait for `downloaded 0.1.0-rc.2, installs on quit` in `logs/server.log`. Choose **Stop HyperIdle**, reopen and expect rc.2 under This app with the same workspaces.
- On the second Mac, wait for the same download, log out without stopping and log back in. Expect the workspace to resume in the background. If still on rc.1, choose **Stop HyperIdle** and reopen to verify rc.2.
- Open the updated app from the saved Dock icon, leave a workspace running and log out and back in. Expect the same icon to work and the workspace to resume without another approval.
- Check the server package grants this repository write access and is public. Expect `docker pull ghcr.io/idle-builders/hyperidle-server:0.1.0-rc.1` to work without signing in.
- On amd64, run the [Compose stack](../../docs/deployment/self-hosting.md) with `HYPERIDLE_IMAGE_TAG=0.1.0-rc.1`. Expect migrations to finish and `/api/health` to answer.
- Before the first stable release, replace the tap's cask (`HyperIdle Native.app`, macOS 14, `auto_updates`, `zap` only the update cache) and set the secret `HOMEBREW_TAP_TOKEN`, publish, then `brew tap idle-builders/tap && brew install --cask hyperidle`, expect the released app to install and start.
