# Self-hosting

Run one HyperIdle server for your team on a host you control, with [Docker Compose](#docker-compose), as a [Mac service](#mac-service), or in a [cluster](shared-backend.md#in-a-cluster). The server runs no agents; each Mac runs its own (see [deployment](index.md)).

## Settings

| Variable | Required | Notes |
|---|---|---|
| `HYPERIDLE_API_KEY` | **Yes** | The server's own key, for checks by hand. The server exits at startup without it. `openssl rand -hex 32` makes one. |
| `DATABASE_URL` | **Yes** | PostgreSQL connection string ([TLS options](shared-backend.md#database-connection)). |
| `PORT` | No | Default `3001`. |
| `HYPERIDLE_SIGN_IN_ISSUER` | To let people join | Your OpenID Connect provider's issuer, exactly as it states it, including any trailing slash. |
| `HYPERIDLE_SIGN_IN_CLIENT_ID` | With the issuer | The Mac app's client id at that provider. |

## The server image

`Dockerfile.deploy` builds the image: the server, its migrations and the bundled plugins. It runs as UID 1000, works with a read-only root filesystem and writes only to `/tmp`.

**No image of this server is published yet.** From the first [release](releases.md#publishing) on, `ghcr.io/idle-builders/hyperidle-server:<version>` holds it for amd64 and arm64, and stable releases also set `latest`. Until then, build the image yourself, from a checkout:

```sh
docker build -f Dockerfile.deploy -t ghcr.io/idle-builders/hyperidle-server:local .
```

Give Docker about 6 GB of memory for the build. It builds for the machine's own processor; add `--platform linux/amd64` or `linux/arm64` to build for another.

## Docker Compose

**Upgrading a server that kept plugin files on disk?** Before the first `up` with the new image, stop the old server and back up the database. Run `docker compose run --rm -v EXISTING_VOLUME:/data:ro migrate` with the actual name of the old `server_data` volume. Migration 0138 reads those files once. Without them, installed contributions remain but restore needs a reinstall.

`docker-compose.yml` runs PostgreSQL 18, a one-shot `migrate` container and the server. Only this host can reach the database (port 5432) and the server (port 3001). From the checkout, after building the image above:

```sh
cp .env.example .env    # set POSTGRES_PASSWORD and HYPERIDLE_API_KEY; add the two sign-in variables
docker compose up -d
```

`docker-compose.yml` uses `ghcr.io/idle-builders/hyperidle-server:local` by default, the image you built (`HYPERIDLE_IMAGE_TAG` overrides the tag). Use only letters and digits in `POSTGRES_PASSWORD`, since it becomes part of an address; `openssl rand -hex 24` makes one. The server starts once `migrate` has finished; if a migration fails, the server does not start and `docker compose logs migrate` says why.

Check it:

```sh
curl http://127.0.0.1:3001/api/health
curl -H "X-API-Key: YOUR_HYPERIDLE_API_KEY" http://127.0.0.1:3001/api/health/auth
```

The database, installed plugins included, is kept in the `postgres_data` volume. `docker compose down` keeps it; `down -v` deletes it.

Before the first upgrade from a version without migration locks, run `docker compose stop server` and stop any other server on this database. Those versions cannot block a migration.

To update, get the new code, build the image again and run `docker compose up -d`. Should `docker compose logs migrate` say `servers of this workspace still run; stop them first`, this update needs them stopped: run `docker compose stop server`, stop any other server on this database, then run `docker compose up -d` again.

To use a database elsewhere, set `DATABASE_URL` in `.env`. Compose still starts its own PostgreSQL container and requires `POSTGRES_PASSWORD`.

## Mac service

`deploy/bin/service` runs the server as a LaunchAgent: it starts at login and restarts after a crash. You need a checkout, [Rust](https://rustup.rs) 1.100.1 and a PostgreSQL database whose role may create tables in its schema.

```sh
export DATABASE_URL=postgres://user:password@host:5432/hyperidle
export HYPERIDLE_API_KEY=$(openssl rand -hex 32)
export HYPERIDLE_SIGN_IN_ISSUER=https://id.example.com    # to let people join
export HYPERIDLE_SIGN_IN_CLIENT_ID=your-client-id
deploy/bin/service install
```

`install` builds the server if the binary is missing, applies the migrations and starts it. If a migration fails during reinstall, the service stays stopped. Fix the failure and run `deploy/bin/service install` again. The settings above, and `PORT` if set, are written to `~/Library/LaunchAgents/com.hyperidle.server.plist`, which only you can read. Run `install` again to change them. The server runs from the checkout and logs to `logs/server.log`, so keep the checkout where it is. It listens on every network interface.

| Command | What it does |
|---|---|
| `status` | Whether the server is running |
| `logs` | Follow the log |
| `stop`, `start`, `restart` | As named. Each start applies new migrations first |
| `rebuild` | Build the server again after getting new code. Run `deploy/bin/service restart` separately |
| `uninstall` | Stop the service and remove it. The checkout, log and database stay |

## A server you run yourself

Under any other service manager, build with `cargo build --release --locked -p hyperidle-server`, keep `framework/db/drizzle` and `plugins` with the binary (set `HYPERIDLE_BUNDLED_PLUGINS_DIR` if you move `plugins` out of the checkout), apply the migrations and start it. The [shared backend guide](shared-backend.md#start-the-server) has the commands. If applying them says `servers of this workspace still run; stop them first`, stop every server of that workspace and apply them again. Add `--loopback` when a proxy on the same host is the only way in. A `--loopback` server with no sign-in set up answers only requests addressed to this computer (`localhost`, `127.0.0.1`), unless `HYPERIDLE_TRUST_PROXY=true`. Restart it after a failure: losing the database connection makes the server exit.

## Signing in

People join from the Mac app by signing in at your OpenID Connect provider (Zitadel, Keycloak, Auth0, Okta, …). Whoever your provider lets sign in can join; the first person to join names the company. Without the two sign-in variables nobody can join.

The server reads the provider's settings from `<issuer>/.well-known/openid-configuration` and passes its sign-in addresses to the app. At the provider, create one client for the Mac app:

- a public (native) client using the code flow with PKCE (S256), and no client secret;
- the redirect address `http://127.0.0.1:52817/callback`;
- the scopes `openid profile`;
- ID tokens signed with a public key (such as RS256), not with a shared secret.

HyperIdle knows a person by the token's issuer and `sub`. It takes their first name shown from `name` or `preferred_username` in the ID token. Email is ignored.

The app asks the provider to let the person pick an account (`prompt=select_account`). If the provider reuses a browser session, sign out of the provider or use a separate browser profile before joining as someone else.

The Auth0 and Zitadel steps below come from their documentation and have not been run against a live provider.

### Provider setup: Auth0

Auth0 cannot verify the app's loopback callback, so it may ask teammates to confirm that they want to open HyperIdle. If it does, they confirm. [Auth0 callback confirmation](https://auth0.com/docs/secure/security-guidance/measures-against-app-impersonation)

Start with an [Auth0 free tenant](https://auth0.com/pricing).

1. Sign up at [auth0.com](https://auth0.com) and create a tenant.
2. Go to **Applications → Applications → Create Application**.
3. Enter a name, select **Native**, click **Create**.
4. Under **Settings → Application URIs**, add `http://127.0.0.1:52817/callback` to **Allowed Callback URLs**.
5. Under **Advanced Settings → Grant Types**, confirm **Authorization Code** is enabled.
6. Click **Save Changes**.
7. Under **Credentials → Application Authentication**, confirm the authentication method is **None**. For a workspace limited to your teammates, enable only a dedicated database connection under the application's **Connections** tab. In **Authentication → Database → your connection**, turn on **Disable Sign Ups**.
8. Under **User Management → Users → Create User**, create each teammate in that database connection.
9. Copy **Domain** and **Client ID** from the application's **Settings**. Auth0's issuer is the domain, including any region suffix, with a trailing slash.
   ```dotenv
   HYPERIDLE_SIGN_IN_ISSUER=https://YOUR_AUTH0_DOMAIN/
   HYPERIDLE_SIGN_IN_CLIENT_ID=YOUR_AUTH0_CLIENT_ID
   ```

[Auth0 application settings](https://auth0.com/docs/get-started/applications/application-settings)

### Provider setup: Zitadel

Use a [free Zitadel Cloud instance](https://zitadel.com/pricing) or a [self-hosted instance](https://zitadel.com/docs/self-hosting/deploy/overview).

1. Create a Zitadel instance (self-hosted or cloud) and open the management console.
2. Create a **Project** (or use an existing one).
3. Inside the project, click **New** in the Applications section. Enter a name and choose **Native**. Zitadel skips the authentication method step for Native apps and uses PKCE for user sign-in.
4. On the **Redirect URIs** step, enable **Development Mode** to allow the app's HTTP loopback callback. Add `http://127.0.0.1:52817/callback` exactly, then click **Continue → Create**.
5. Copy the **Client ID**. Open the application's **Token Settings**, enable **User Info inside ID Token**, and save. This puts the person's name in the ID token. [Zitadel token settings](https://zitadel.com/docs/apis/openidoauth/endpoints#required-request-parameters)
6. For each teammate who needs an account, go to **Users → New → Human User** and enter their details. If you only see **Human User [deprecated]**, enable **Use V2 Api in Management Console for User creation** in **Default Settings**.
   - With email delivery configured, send an invitation. Have the teammate finish setup before joining HyperIdle. [Zitadel email setup](https://zitadel.com/docs/guides/manage/customize/notification-providers#smtp-providers)
   - For an instance without email delivery, mark their email as verified, choose **Set an initial password for the user**, require a password change, and share their login name and temporary password privately.
7. To limit access to specific people on your Zitadel instance, add a project role such as `member` and enable **Check Role Assignment on Authentication** in the project's **General** settings. In **Role Assignments** (called **Authorizations** in older consoles), assign the role to everyone who should be able to join, including yourself.
8. Set the two variables on your HyperIdle server. Use your full Zitadel instance domain, including `.zitadel.cloud` for the default cloud domain, without a trailing slash.
   ```dotenv
   HYPERIDLE_SIGN_IN_ISSUER=https://YOUR_ZITADEL_DOMAIN
   HYPERIDLE_SIGN_IN_CLIENT_ID=YOUR_ZITADEL_CLIENT_ID
   ```

[Zitadel application settings](https://zitadel.com/docs/guides/manage/console/applications-overview) · [Inviting users](https://zitadel.com/docs/guides/integrate/onboarding/end-users) · [Console user creation without email](https://github.com/zitadel/zitadel/issues/9430) · [Zitadel project settings](https://zitadel.com/docs/guides/manage/console/projects-overview) · [Role assignments](https://zitadel.com/docs/guides/manage/console/roles)

Then [join from a Mac](shared-backend.md#join-from-a-mac). With Docker Compose, put the variables in `.env` and run `docker compose up -d` again.

## Troubleshooting

| The server says | Cause | Fix |
|---|---|---|
| `HYPERIDLE_API_KEY is required. Set it in your environment.` | No key. | Set `HYPERIDLE_API_KEY`. |
| `Missing DATABASE_URL` | No database. | Set `DATABASE_URL`. |
| `Workspace unavailable` | The database cannot be reached. The log line before it says why. | Check the address, password and [TLS options](shared-backend.md#database-connection). |
| `Workspace migrations required` | The database has no tables yet, or older ones. | Apply the migrations. |
| `Workspace database is newer than this server` | A newer version changed the database. | Run that version, or restore a database backup. |
| `Workspace migration failed` | The log line before it says why. For example: the role cannot create tables in its schema, no schema is on `search_path`, the database was migrated by a newer version, or servers of the workspace still run. | Fix the role or schema; run the newest image; [stop the servers](shared-backend.md#updates-that-need-the-servers-stopped). |
| `Cannot bind API port` | The port is taken. | Change `PORT`. |

If `GET /api/join` answers `The sign-in service did not answer.`, check that `HYPERIDLE_SIGN_IN_ISSUER` matches the provider's `issuer` exactly and that the server can reach it. A `401` there means the sign-in variables are not both set.

## HTTPS proxy

The server speaks plain HTTP. Serve it behind HTTPS with a proxy or a tunnel; with Apache, use Apache 2.4 with SSL, proxy, proxy_http and proxy_wstunnel enabled. Copy `tools/shared/apache.conf` to the include path below. In the TLS virtual host for your workspace domain, use your certificate and key paths.

```apache
<VirtualHost *:443>
    ServerName studio.example.org
    SSLEngine on
    SSLCertificateFile /etc/ssl/studio/fullchain.pem
    SSLCertificateKeyFile /etc/ssl/studio/key.pem
    Define HYPERIDLE_PORT 3001
    Include /etc/apache2/hyperidle/apache.conf
</VirtualHost>
```

The example allows WebSockets to stay idle for 24 hours so quiet calls survive the ordinary HTTP timeout. Test the Apache configuration before reloading it. Check `https://studio.example.org/api/health` for status `ok` and the expected version. Then join from a Mac and confirm live updates.

## Rehearse on a Mac

From the repository root, use the [PostgreSQL build instructions](../../tools/postgres-mac/README.md) to set `HI_POSTGRES_BIN`. Run the following command with the built-in Apache available.

```sh
cargo test --locked -p hyperidle-server --test server join::shared_https::shared_https_restart -- --ignored
```

The test creates a temporary database, runs migrations twice, and starts an isolated Apache process on loopback. It uses a temporary certificate trusted only by the test clients and a simulated identity provider. It joins once, creates a task and receives a live update. Then it restarts the server and reads the saved task with the original key, waits past the HTTP timeout and verifies another live update. It leaves the system Apache configuration and certificate trust unchanged.
