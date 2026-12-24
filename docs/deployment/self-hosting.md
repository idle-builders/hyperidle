# Self-hosting

Choose a host you control. This example runs one HyperIdle server, PostgreSQL 18 and an HTTPS proxy together on that host. Each Mac runs its own agents. The server listens on IPv4 loopback. Only the proxy needs to accept remote connections.

## Set up the service

Build with `cargo build --release --locked -p hyperidle-server`. Keep the workspace migrations and their journal with the binary. In a dedicated database, connect as the service role and run `CREATE SCHEMA studio;` once. The role must own that schema.

Follow the [shared backend instructions](shared-backend.md) to migrate the schema and set up browser sign-in. Set `HYPERIDLE_VERSION=1.0.0` for the current Mac client and `PORT=3001`. Run the server under a service manager that restarts it after failure. Losing the database connection causes the server to exit.

## Configure the HTTPS proxy with Apache

Use Apache 2.4 with SSL, proxy, proxy_http and proxy_wstunnel enabled. Copy `tools/shared/apache.conf` to the include path below. In the TLS virtual host for your workspace domain, use your certificate and key paths.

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

The example allows WebSockets to stay idle for 24 hours so quiet calls survive the ordinary HTTP timeout. Keep query strings out of access logs. WebSocket URLs contain short-lived tickets. Test the Apache configuration before reloading it. Check `https://studio.example.org/api/health` for status `ok` and the expected version. Then join from a Mac and confirm live updates.

## Rehearse on a Mac

From the repository root, use the [PostgreSQL build instructions](../../tools/postgres-mac/README.md) to set `HI_POSTGRES_BIN`. Run the following command with the built-in Apache available.

```sh
cargo test --locked -p hyperidle-server --test join shared_https_restart -- --ignored
```

The test creates a temporary database, runs migrations twice, and starts an isolated Apache process on loopback. It uses a temporary certificate trusted only by the test clients and a simulated identity provider. It joins once, creates a task and receives a live update. Then it restarts the server and reads the saved task with the original key, waits past the HTTP timeout and verifies another live update. It leaves the system Apache configuration and certificate trust unchanged.
