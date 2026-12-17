# HyperIdle

An operating system for AI-first companies. Agents do the work, people check it, knowledge builds up. HyperIdle handles teams, work, and knowledge around the agent programs you already use (`claude`, `codex`, `opencode`, `cursor-agent`). Those programs keep their own logins; HyperIdle needs no API key.

## Install the desktop app

Open [GitHub Releases](https://github.com/idle-builders/hyperidle/releases) and choose the newest version, including pre-releases. Under Assets, download the `arm64.dmg` for Apple Silicon or the `x64.dmg` for Intel. Open the DMG and drag HyperIdle to Applications.

`brew tap idle-builders/tap && brew install --cask hyperidle` installs the latest stable release on Apple Silicon.

## Run from source

Needs Node.js 24 or newer and Git.

```bash
git clone git@github.com:idle-builders/hyperidle.git
cd hyperidle
npm install
npm run setup          # local database + migrations
npm run dev            # server :3001 + web :5173
```

Open <http://localhost:5173>. Do not set `HYPERIDLE_API_KEY`: the dev server and web app share a default key, and a custom one gets every request refused with 401.

`npm run dev` runs no agents. To run agents from source, use `npm run dev:desktop` (desktop shell + web dev server).

## Docs

Start at [`docs/index.md`](docs/index.md): product, user guide, developer guide, deployment, architecture, agent layer, objects, interface.

## Report a problem

In the desktop app, choose **Help → Report a problem**, or open your person page at the bottom of the sidebar and choose **Report a problem** under **This app**. GitHub opens a draft issue with your version and OS filled in. Use **Help → Open Logs Folder** to find logs to attach.

You can also [open an issue directly](https://github.com/idle-builders/hyperidle/issues/new?title=Bug+report).

## Contributing

- [`CLAUDE.md`](CLAUDE.md) — rules for working in this repo
- [`ETHOS.md`](ETHOS.md) — builder philosophy
- [`docs/guides/developer/`](docs/guides/developer/index.md) — getting started, commands, testing, linting

## License

Apache 2.0 — see [LICENSE](LICENSE).
