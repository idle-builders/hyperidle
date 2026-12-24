# Self-hosting

The shared Rust server needs PostgreSQL 18 on the same host and an OpenID Connect provider. It binds to IPv4 loopback. Put an HTTPS reverse proxy in front for remote access and allow WebSocket upgrades under the API path.

Build the service with `cargo build --release --locked -p hyperidle-server`. Keep the workspace SQL directory and its journal with the binary. Follow the [shared backend instructions](shared-backend.md) before starting it.

Each Mac runs its own agent runner. The shared service does not launch agent programs.
