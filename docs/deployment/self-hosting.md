# Self-Hosting

The **cloud** profile runs HyperIdle against a managed Postgres instance. The remote-server application boots with an empty harness pool, so it runs no agents (see [where agents run](index.md)).

Profile defaults are in `applications/remote-server/src/profiles.ts`.

## Required environment variables

| Variable | Required | Notes |
|---|---|---|
| `HYPERIDLE_API_KEY` | **Yes** | The server's own key, for checks by hand. Server exits at startup without it for vps/cloud profiles (`applications/remote-server/src/validate-startup-env.ts`). |
| `DATABASE_URL` | **Yes** | PostgreSQL connection string. |
| `HYPERIDLE_PROFILE` | No | `cloud` (default: `laptop`). |
| `PORT` | No | Default `3001`. |
| `HYPERIDLE_SIGN_IN_ISSUER` | To let people join | Your OpenID Connect provider's issuer, e.g. `https://id.example.com`. |
| `HYPERIDLE_SIGN_IN_CLIENT_ID` | With the issuer | The desktop app's client id at that provider. |
| `HYPERIDLE_STATIC_DIR` | When starting the server directly | Path to the built web app (`layers/core-ui/dist` after `npm run build`). The Docker image and the root `npm start` script set it automatically. |

## Signing in

People join from the desktop app by signing in at your OpenID Connect provider (Zitadel, Keycloak, Auth0, Okta, …). Whoever your provider lets sign in can join; the first person to join names the team. Without the two sign-in variables nobody can join.

The server reads the provider's settings from `<issuer>/.well-known/openid-configuration` and passes its sign-in addresses to the app. At the provider, create one client for the desktop app:

- a public (native) client using the code flow with PKCE, and no client secret;
- the redirect address `http://127.0.0.1:52817/callback`;
- the scopes `openid email profile`, with `email` and `email_verified: true` in the ID token. Claims available only from the userinfo endpoint are insufficient.

The app asks the provider to let the person pick an account (`prompt=select_account`). If the provider reuses a browser session, sign out of the provider or use a separate browser profile before joining as someone else.

Serve the server behind HTTPS (a proxy or tunnel); the server itself speaks plain HTTP.

The [integration test](../../applications/desktop/__tests__/join-oidc-flow.integration.test.ts) runs the desktop sign-in client, loopback callback, and server join for two people against a local test provider. The Auth0 and Zitadel setup steps below come from their documentation. Live provider setup and the desktop UI still need a manual run.

### Provider setup: Auth0

Auth0 classifies the desktop loopback callback as non-verifiable. Depending on your tenant settings and the sign-in flow, Auth0 may ask teammates to confirm that they want to open HyperIdle. If prompted, confirm to return to the desktop app. [Auth0 callback confirmation](https://auth0.com/docs/secure/security-guidance/measures-against-app-impersonation)

Start with an [Auth0 free tenant](https://auth0.com/pricing).

1. Sign up at [auth0.com](https://auth0.com) and create a tenant.
2. Go to **Applications → Applications → Create Application**.
3. Enter a name, select **Native**, click **Create**.
4. Under **Settings → Application URIs**, add `http://127.0.0.1:52817/callback` to **Allowed Callback URLs**.
5. Under **Settings → OpenID Connect Settings**, enable **Allow this application to identify the user** and allow the `email` and `profile` scopes. HyperIdle requests those scopes and `openid` when opening the browser. Under **Advanced Settings → Grant Types**, confirm **Authorization Code** is enabled.
6. Click **Save Changes**.
7. Under **Credentials → Application Authentication**, confirm the authentication method is **None**. For a workspace limited to your teammates, enable only a dedicated database connection under the application's **Connections** tab. In **Authentication → Database → your connection**, turn on **Disable Sign Ups**.
8. Under **User Management → Users → Create User**, create each teammate in that database connection. Each person needs to verify their email before joining. To resend the link, open the user and choose **Actions → Send Verification Email**.
9. Copy **Domain** and **Client ID** from the application's **Settings** into your HyperIdle server environment. Use the full domain shown, including any region suffix.
   ```dotenv
   HYPERIDLE_SIGN_IN_ISSUER=https://YOUR_AUTH0_DOMAIN
   HYPERIDLE_SIGN_IN_CLIENT_ID=YOUR_AUTH0_CLIENT_ID
   ```

[Auth0 application settings](https://auth0.com/docs/get-started/applications/application-settings) · [Resend a verification email](https://support.auth0.com/center/s/article/How-to-Resend-a-User-Verification-Email)

### Provider setup: Zitadel

Use a [free Zitadel Cloud instance](https://zitadel.com/pricing) or a [self-hosted instance](https://zitadel.com/docs/self-hosting/deploy/overview).

1. Create a Zitadel instance (self-hosted or cloud) and open the management console.
2. Create a **Project** (or use an existing one).
3. Inside the project, click **New** in the Applications section. Enter a name and choose **Native**. Zitadel skips the authentication method step for Native apps and uses PKCE for user sign-in.
4. On the **Redirect URIs** step, enable **Development Mode** to allow the desktop app's HTTP loopback callback. Add `http://127.0.0.1:52817/callback` exactly, then click **Continue → Create**.
5. Copy the **Client ID**. Open the application's **Token Settings**, enable **User Info inside ID Token**, and save. This includes the email claims HyperIdle needs in the ID token. [Zitadel token settings](https://zitadel.com/docs/apis/openidoauth/endpoints#required-request-parameters)
6. For each teammate who needs an account, go to **Users → New → Human User** and enter their details. If you only see **Human User [deprecated]**, enable **Use V2 Api in Management Console for User creation** in **Default Settings**.
   - With email delivery configured, send an invitation for authentication setup and email verification. Have the teammate finish setup before joining HyperIdle. [Zitadel email setup](https://zitadel.com/docs/guides/manage/customize/notification-providers#smtp-providers)
   - For an instance without email delivery, confirm the teammate's email address and mark it as verified. Choose **Set an initial password for the user**, require a password change, and share their login name and temporary password privately. They'll change the password when they sign in.
7. To limit access to specific people on your Zitadel instance, add a project role such as `member` and enable **Check Role Assignment on Authentication** in the project's **General** settings. In **Role Assignments** (called **Authorizations** in older consoles), assign the role to everyone who should be able to join, including yourself. Zitadel requires each person signing in to have at least one role in this project.
8. Set the two variables on your HyperIdle server. Use your full Zitadel instance domain, including `.zitadel.cloud` for the default cloud domain.
   ```dotenv
   HYPERIDLE_SIGN_IN_ISSUER=https://YOUR_ZITADEL_DOMAIN
   HYPERIDLE_SIGN_IN_CLIENT_ID=YOUR_ZITADEL_CLIENT_ID
   ```

[Zitadel application settings](https://zitadel.com/docs/guides/manage/console/applications-overview) · [Inviting users](https://zitadel.com/docs/guides/integrate/onboarding/end-users) · [Console user creation without email](https://github.com/zitadel/zitadel/issues/9430) · [Zitadel project settings](https://zitadel.com/docs/guides/manage/console/projects-overview) · [Role assignments](https://zitadel.com/docs/guides/manage/console/roles)

### Join from the desktop app

Start the server with the updated environment. With Docker Compose, put the variables in `.env` beside `docker-compose.yml` and run `docker compose up -d`.

1. On a fresh HyperIdle desktop install, choose **Join a shared workspace instead**, enter the HyperIdle server's HTTPS address, and click **Sign in and join**.
2. Sign in with the first verified account. If the server is new, name the company in the desktop app and click **Sign in and join** again.
3. On the second person's fresh desktop install, use the same server address and sign in with their own verified account. The app should reopen in the same workspace under their own name, without asking for a company name.

## The server image

Every commit on `main` is published as `ghcr.io/idle-builders/hyperidle-server:<commit SHA>` (and `:main`), built from `Dockerfile.deploy` by `.github/workflows/server-image.yml`. Run a pinned SHA in production.

## Cloud (managed Postgres)

`HYPERIDLE_PROFILE=cloud` runs against a managed Postgres instance (Neon, Supabase, RDS, …).

```bash
export DATABASE_URL=postgres://user:pass@host:5432/hyperidle
export HYPERIDLE_PROFILE=cloud
export HYPERIDLE_API_KEY=$(openssl rand -hex 32)
npm run build            # builds the web app into layers/core-ui/dist
npm run db:migrate:pg    # applies migrations (no CREATE SCHEMA — safe for a restricted role)
npm start                # serve the built frontend + API; factory bootstrap runs at boot
```

The server runs `applyFactoryCoreState` on every boot — no separate bootstrap step is needed.

**Connection pool:** default 10 connections; override via `PG_POOL_SIZE` (`framework/db/src/connection.ts`).

**Health check:** `curl $API_URL/api/health`.

## Postgres migration tooling

Two migration runners exist:

| Command | What it does |
|---|---|
| `npm run db:migrate:pg` | Custom runner (`framework/db/src/migrate-pg.ts`) — applies migrations without `CREATE SCHEMA`, safe for a schema-scoped tenant role |
| `npm run db:migrate` | drizzle-kit migrate against `DATABASE_URL` — requires database-level CREATE, not suitable for a restricted role |

Use `db:migrate:pg` in production. Use `npm run db:migrate` locally when you have full database access.

Companion commands:

| Command | What it does |
|---|---|
| `npm run db:bootstrap:pg -- --demo` | Seeds the Northwind demo world — only needed if you want demo data |
| `npm run db:seed:pg` | Factory bootstrap (the `system:propagation` actor) — not needed for normal deploys, server does it at boot |

## VPS (Docker Compose)

The `docker-compose.yml` at repo root defines a three-service stack: Postgres, a one-shot migrate container, and the production server, both from the published server image (`HYPERIDLE_IMAGE_TAG`, default `main`). The server also serves the built web SPA from `HYPERIDLE_STATIC_DIR` — no separate frontend container.

```bash
cp .env.example .env                          # set POSTGRES_PASSWORD and HYPERIDLE_API_KEY; add the two sign-in variables
docker compose up -d                          # pulls the server image, runs migrate, starts server
```

On `docker compose up`:
1. `postgres` starts and passes its healthcheck.
2. `migrate` runs `npx tsx framework/db/src/migrate-pg.ts` against Postgres, then exits.
3. `server` starts once migrate exits successfully, serving the API and built web SPA on port 3001.

The server runs factory bootstrap at boot (the `system:propagation` actor is created automatically).

**Health checks:**
```bash
curl http://127.0.0.1:3001/api/health
curl -H "X-API-Key: $HYPERIDLE_API_KEY" http://127.0.0.1:3001/api/health/auth
curl http://127.0.0.1:3001/   # HTML 200 — web SPA
```

## Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| `HYPERIDLE_API_KEY is required for VPS/cloud profiles` | Server started without a key. | Export `HYPERIDLE_API_KEY` before starting. |
| `Invalid profile: "…". Must be one of: laptop, vps, cloud.` | Typo in `HYPERIDLE_PROFILE`. | Use `laptop`, `vps`, or `cloud`. |
| `Cloud profile requires DATABASE_URL env var or --db-url.` | Cloud profile without a URL. | Export `DATABASE_URL` or pass `--db-url`. |
| Postgres pool exhausted | Too few connections. | Raise `PG_POOL_SIZE` (default 10). |

## Other profiles

- Local development: [laptop](laptop.md)
- Desktop app releases (primary end-user distribution): [releases](releases.md)
- Shared K8s backend: [shared-backend](shared-backend.md)
