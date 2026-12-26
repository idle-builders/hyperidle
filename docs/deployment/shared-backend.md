# Shared backend

## Start the server

Use a dedicated database and an existing empty schema owned by the service role. Set `DATABASE_URL` to its PostgreSQL connection, on this host or another (see [the database connection](#database-connection)). For a schema called `studio`, run this from the checkout root.

```sh
target/release/hyperidle-server --migrate-shared studio "$PWD/framework/db/drizzle"
```

Register a public native client with your OpenID Connect provider. Enable authorization code with PKCE (S256), allow `openid profile`, and register `http://127.0.0.1:52817/callback` exactly. Limit access to your team at the provider.

Set a private `HYPERIDLE_API_KEY` for the deployment. Configure `HYPERIDLE_SIGN_IN_ISSUER` and `HYPERIDLE_SIGN_IN_CLIENT_ID` for browser sign-in. Keep the deployment key on the server. Copy the issuer exactly, including any trailing slash. Use one issuer per workspace. If you change providers, old keys stop working immediately. The first successful sign-in with the new provider closes the old sessions and releases their agents.

```sh
target/release/hyperidle-server --shared-schema studio --loopback
```

The server listens on port 3001, or on `PORT`. Without `--loopback` it listens on every network interface, as a container needs. With it, only this host can connect. Sign-in is on only when both sign-in variables are set. Check `/api/health` and `/api/join` before connecting a client. Use [HTTPS for remote access](self-hosting.md).

## Database connection

`DATABASE_URL` takes `sslmode` and `sslrootcert`:

| `sslmode` | Connection |
|---|---|
| not set, `disable` | No TLS. |
| `require`, `prefer`, `allow` | TLS. No certificate is checked. |
| `verify-ca` | TLS. The certificate's authority is checked, the host name is not. |
| `verify-full` | TLS. Authority and host name are both checked. |

`sslrootcert` names a PEM file with the authorities to trust. Without it, or if the file cannot be read, the host's own authorities are used.

## Plugins

Plugins that ship with the server are read from the checkout's `plugins` folder, or from `HYPERIDLE_BUNDLED_PLUGINS_DIR`. Installed plugins are kept in `installed-plugins` in the folder the server starts in, or in `HYPERIDLE_INSTALLED_PLUGINS_DIR`.

## Join from a Mac

In the current source build, open HyperIdle and choose **Join a shared workspace**. Enter your server address and complete sign-in in your browser. If you are the first person, enter a company name when prompted. The app remembers this workspace for your next launch.

Each Mac can stay signed in independently. **Stop** pauses the workspace on this Mac and keeps its sign-in. **Sign out this Mac** stops the local runner, revokes this Mac’s access to that workspace and keeps local drafts. Other Macs stay connected.

## Provider sign-out

Register the shared server’s public URL ending in `/api/auth/backchannel-logout` as the client’s OpenID Connect back-channel logout URL. For example, use `https://studio.example.org/api/auth/backchannel-logout`. Allow the provider to POST to that URL through the proxy. Keep the Mac callback above for sign-in.

The server checks the provider’s signature and matches its session ID or, for account-wide notices, its subject. It rejects the affected workspace keys and closes their live connections. A notice for one session leaves the other Mac connected. Test with two sessions and confirm that a fresh sign-in works afterward.

In our Keycloak 26.4.7 rehearsal, turning **Backchannel logout session required** off sent an account-wide notice when an administrator signed a user out everywhere. With it on, Keycloak sent only one session ID. Choose the account-wide setting if provider logout should disconnect every Mac. The in-app **Sign out this Mac** action stays device-specific.

If the provider cannot deliver a notice, existing workspace keys remain valid. Use **Sign out this Mac** on each affected Mac. When a notice arrives, the server revokes the agent keys held by those sessions. Each affected Mac cancels running turns and stops its workspace once it detects the revocation. A disconnected Mac can only detect logout when it reconnects. The server marks affected sessions stopped. On logout, the running Mac keeps pending final reports on disk and replaces unfinished start reports with stopped outcomes so reclaiming an agent cannot replay a stale start. If the Mac was off, it checks the saved login on next launch and prompts for sign-in after rejection. Switching workspaces does not sign out or stop agents.

On first sign-in, HyperIdle creates a person for the exact issuer and subject in the verified ID token. The first person becomes founder. Later people join as members. A name or username supplies the initial display name. Email is optional and ignored. Changing an email keeps the same account. A new subject or issuer creates a separate account even if the email matches.

Start this pre-alpha with a fresh shared schema. A workspace that identified users by email cannot establish who owns those accounts from a new sign-in.

## Reconnect or join from Terminal

To renew an expired sign-in, open **Workspaces**, stop the affected workspace if running, then join again with the same server and account. HyperIdle reuses the matching workspace and keeps your drafts.

For the first pre-release or an explicit command-line profile, choose a new profile directory. Substitute the actual server address below.

```sh
launcher="/Applications/HyperIdle Native.app/Contents/MacOS/hyperidle"
profile="$HOME/Library/Application Support/HyperIdle Studio"
"$launcher" join "$profile" https://studio.example.org
"$launcher" open "$profile"
```

Complete sign-in in your browser. The first person may need to supply a company name in the terminal. The Mac stores the account key in Keychain. Use the same open command to return to this profile. In the first pre-release, Finder opens the private workspace by default.
