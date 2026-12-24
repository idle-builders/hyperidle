# Shared backend

## Start the server

Use a dedicated database and an existing empty schema owned by the service role. Set `DATABASE_URL` to a Unix socket or numeric loopback connection. For a schema called `studio`, run this from the checkout root.

```sh
target/release/hyperidle-server --migrate-shared studio "$PWD/framework/db/drizzle"
```

Register a public native client with your OpenID Connect provider. Enable authorization code with PKCE (S256), allow `openid email profile`, and register `http://127.0.0.1:52817/callback` exactly. The app expects a verified email in the ID token. Limit access to your team at the provider.

Set `HYPERIDLE_VERSION=1.0.0` for the current Mac client. Set a private `HYPERIDLE_API_KEY` for the deployment. Configure `HYPERIDLE_SIGN_IN_ISSUER` and `HYPERIDLE_SIGN_IN_CLIENT_ID` for browser sign-in. Keep the deployment key on the server.

```sh
target/release/hyperidle-server --shared-schema studio
```

The default address is 127.0.0.1 on port 3001. Check `/api/health` and `/api/join` before connecting a client. Use [HTTPS for remote access](self-hosting.md).

## Join from a Mac

In the current source build, open HyperIdle and choose **Join a shared workspace**. Enter your server address and complete sign-in in your browser. If you are the first person, enter a company name when prompted. The app remembers this workspace for your next launch.

Each Mac can stay signed in independently. **Stop** pauses the workspace on this Mac and keeps its sign-in. **Sign out this Mac** stops the local runner, revokes this Mac’s access to that workspace and keeps local drafts. Other Macs stay connected.

The OpenID Connect provider manages sign-out across devices. HyperIdle currently checks the ID token only at sign-in. Signing out at the provider alone leaves existing HyperIdle workspace keys valid.

To renew an expired sign-in, open **Workspaces**, stop the affected workspace if running, then join again with the same server and account. HyperIdle reuses the matching workspace and keeps your drafts.

For the first pre-release or an explicit command-line profile, choose a new profile directory. Substitute the actual server address below.

```sh
launcher="/Applications/HyperIdle Native.app/Contents/MacOS/hyperidle"
profile="$HOME/Library/Application Support/HyperIdle Studio"
"$launcher" join "$profile" https://studio.example.org
"$launcher" open "$profile"
```

Complete sign-in in your browser. The first person may need to supply a company name in the terminal. The Mac stores the account key in Keychain. Use the same open command to return to this profile. In the first pre-release, Finder opens the private workspace by default.
