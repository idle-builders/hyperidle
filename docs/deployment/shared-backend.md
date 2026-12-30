# Shared backend

## Start the server

From the checkout root, build the server with `cargo build --release --locked -p hyperidle-server`. Use a dedicated database and an existing empty schema owned by the service role. Set `DATABASE_URL` to its PostgreSQL connection, on this host or another (see [the database connection](#database-connection)). For a schema called `studio`, run the following command.

```sh
target/release/hyperidle-server --migrate-shared studio "$PWD/framework/db/drizzle"
```

On Linux, the server and the agent runner need PostgreSQL's client library, `libpq` 16 or newer (Debian and Ubuntu: `libpq5`). The server image has it.

Leave out the schema name to use the one the role already works in. The server started without `--shared-schema` serves that schema.

Set `HYPERIDLE_API_KEY`, and set up [signing in](self-hosting.md#signing-in) (`HYPERIDLE_SIGN_IN_ISSUER` and `HYPERIDLE_SIGN_IN_CLIENT_ID`). With `--shared-schema` all three are required: the server exits without them. Keep the server key private. Use one issuer per workspace: if you change providers, old keys stop working immediately, and the first successful sign-in with the new provider closes the old sessions and releases their agents.

```sh
target/release/hyperidle-server --shared-schema studio --loopback
```

The server listens on port 3001, or on `PORT`. Without `--loopback` it listens on every network interface, as a container needs. With it, only this host can connect. Check `/api/health` and `/api/join` before connecting a client. Use [HTTPS for remote access](self-hosting.md#https-proxy).

## In a cluster

**Upgrading a server that kept plugin files on disk?** Stop it first; older servers cannot read plugins afterwards. Copy the old pod's `/data` before it goes and run the new image's migration once with that copy at `/data`. Without the files everything the plugins added stays, but restore needs a reinstall.

`deploy/chart/` is a Helm chart: a deployment, a service, an optional ingress and a `migrate` init-container. It runs the [server image](self-hosting.md#the-server-image), of the chart's version. To run an image you built, push it to a registry your cluster can pull from and name it.

The namespace must already hold two secrets: `database-url` (key `DATABASE_URL`) and `app-secrets` (key `HYPERIDLE_API_KEY`).

```sh
helm upgrade --install hyperidle deploy/chart --namespace YOUR_NAMESPACE \
  --set image.repository=registry.example.com/hyperidle-server --set image.tag=YOUR_TAG \
  --set signIn.issuer=https://id.example.com --set signIn.clientId=YOUR_CLIENT_ID
```

| Value | For |
|---|---|
| `image.repository`, `image.tag` | The image to run. Without a tag, the chart's `appVersion` |
| `imagePullSecrets` | A private registry |
| `signIn.issuer`, `signIn.clientId` | [Signing in](self-hosting.md#signing-in). Empty: nobody can join |
| `database.caSecret` | A secret holding `ca.crt`, if a private CA signed the database's certificate. `DATABASE_URL` needs no change |
| `ingress.enabled`, `ingress.host` | An nginx ingress. It has no TLS block: HTTPS ends at the edge in front of the cluster |

The pod runs as UID 1000 with a read-only root filesystem and writes only to the `/tmp` volume. All lasting state is in PostgreSQL.

By default, each new pod runs the migrations first, in the schema the database role works in, without creating a schema. If a migration fails, the new pod stays in `Init` and the old one keeps serving.

The chart runs two copies of the server (`replicaCount`; one works too). During a rolling update, Kubernetes waits for a new copy to be ready before stopping an old one. The old copy serves for 5 more seconds, then has up to 20 seconds to close live connections and finish requests. People and runners stay online for 10 seconds to reconnect. Reconnecting in that time keeps people in their calls.

### Updates that need the servers stopped

For the first upgrade from a version without migration locks, stop all old servers before upgrading. They hold no lock, so the migration cannot detect them.

After that, an update whose migrations only add runs beside the old servers. Any other one waits 25 seconds for them, then changes nothing: the new pod stays in `Init` and `kubectl logs NEW_POD -c migrate --namespace YOUR_NAMESPACE` (`kubectl get pods --namespace YOUR_NAMESPACE` names it) says `servers of this workspace still run; stop them first`. Stop them, then run the upgrade again:

```sh
kubectl scale deploy/hyperidle --replicas=0 --namespace YOUR_NAMESPACE
helm upgrade --install hyperidle deploy/chart --namespace YOUR_NAMESPACE  # with your values
kubectl scale deploy/hyperidle --replicas=2 --namespace YOUR_NAMESPACE  # your replicaCount
```

Rolling back to an older image works if the newer migrations only added. Otherwise the old server refuses to start: restore a database backup.

A running deployment keeps its values and cluster credential in its own repository; nothing in this repository deploys anywhere. The platform provides the database role and schema, the two secrets, the sign-in client and the host.

The Mac app joins servers of its own major version. `GET /api/health` reports the server's.

## Database connection

`DATABASE_URL` takes `sslmode` and `sslrootcert`:

| `sslmode` | Connection |
|---|---|
| not set, `disable` | No TLS. |
| `require`, `prefer`, `allow` | TLS. No certificate is checked. |
| `verify-ca` | TLS. The certificate's authority is checked, the host name is not. |
| `verify-full` | TLS. Authority and host name are both checked. |

A server on a Mac cannot encrypt this connection: the Mac app's copy of the library is built without TLS. Every mode but `disable` is refused there.

`sslrootcert` names a PEM file with the authorities to trust. Without it, or if the file cannot be read, the host's own authorities are used.

Each copy of the server holds four connections, and listens on one of them for changes. A pooler in between must keep one database session per connection: PgBouncer in `session` mode works, `transaction` mode does not.

## Plugins

Plugins that ship with the server are read from the checkout's `plugins` folder, or from `HYPERIDLE_BUNDLED_PLUGINS_DIR`.

## Join from a Mac

Open HyperIdle and choose **Join a shared workspace instead** on the first-start page, or **Join a shared workspace** in **Workspaces**. Enter your server address and complete sign-in in your browser. If you are the first person, enter a company name when prompted. The app remembers this workspace for your next launch.

Each Mac can stay signed in independently. **Stop** pauses the workspace on this Mac and keeps its sign-in. **Sign out this Mac** stops the local runner, revokes this Mac’s access to that workspace and keeps local drafts. Other Macs stay connected.

## Provider sign-out

Register the shared server’s public URL ending in `/api/auth/backchannel-logout` as the client’s OpenID Connect back-channel logout URL. For example, use `https://studio.example.org/api/auth/backchannel-logout`. Allow the provider to POST to that URL through the proxy. Keep the [Mac callback](self-hosting.md#signing-in) for sign-in.

The server checks the provider’s signature and matches its session ID or, for account-wide notices, its subject. It rejects the affected workspace keys and closes their live connections. A notice for one session leaves the other Mac connected. Test with two sessions and confirm that a fresh sign-in works afterward.

With Keycloak 26.4.7, turning **Backchannel logout session required** off sent an account-wide notice when an administrator signed a user out everywhere. With it on, Keycloak sent only one session ID. Choose the account-wide setting if provider logout should disconnect every Mac. The in-app **Sign out this Mac** action stays device-specific.

If the provider cannot deliver a notice, existing workspace keys remain valid. Use **Sign out this Mac** on each affected Mac. When a notice arrives, the server revokes the agent keys held by those sessions. Each affected Mac cancels running turns and stops its workspace once it detects the revocation. A disconnected Mac can only detect logout when it reconnects. The server marks affected sessions stopped. On logout, the running Mac keeps pending final reports on disk and replaces unfinished start reports with stopped outcomes so reclaiming an agent cannot replay a stale start. If the Mac was off, it checks the saved login on next launch and prompts for sign-in after rejection. Switching workspaces does not sign out or stop agents.

Changing an email at the provider keeps the same account; a new subject or issuer creates a separate account even if the email matches. Start with a fresh shared schema: a workspace that identified users by email cannot establish who owns those accounts from a new sign-in.

## Reconnect or join from Terminal

To renew an expired sign-in, open **Workspaces**, stop the affected workspace if running, then join again with the same server and account. HyperIdle reuses the matching workspace and keeps your drafts.

For an explicit command-line profile, choose a new profile directory. Substitute the actual server address below.

```sh
launcher="/Applications/HyperIdle Native.app/Contents/MacOS/hyperidle"
profile="$HOME/Library/Application Support/HyperIdle Studio"
"$launcher" join "$profile" https://studio.example.org
"$launcher" open "$profile"
```

Complete sign-in in your browser. The first person may need to supply a company name in the terminal. The Mac stores the account key in Keychain. Use the same open command to return to this profile.
