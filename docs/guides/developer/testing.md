# Testing

Run `cargo test --locked --workspace` for the default suite. On macOS set `HYPERIDLE_TEST_WEBKIT=1` to include isolated previews and synthetic audio. These tests use generated sounds.

## Database tests

Use an isolated PostgreSQL 18 instance with permission to create disposable databases. Set `HYPERIDLE_TEST_PG` to a local connection string. Never use a production cluster. The storage library's backup tests start their own databases, so also set `HI_POSTGRES_BIN` to the `bin` folder of PostgreSQL 18, such as the [built runtime](../../../tools/postgres-mac/README.md).

```sh
export HI_POSTGRES_BIN="$PWD/target/PostgreSQL runtime/bin"
export RUST_TEST_THREADS=2
cargo test --locked -p hyperidle-server -- --include-ignored
cargo test --locked -p hyperidle-storage --lib --test postgres -- --include-ignored
```

For packaged startup, recovery and backup tests, use the built runtime.

```sh
export HI_POSTGRES_BIN="$PWD/target/PostgreSQL runtime/bin"
cargo test --locked -p hyperidle-storage --test cluster --test restart --test restore -- --ignored
tools/app-mac/test.sh "$PWD/target/HyperIdle Development.app"
```

## Real agent programs

Some ignored tests drive a signed-in Claude Code or Codex against a real model. Run them by name on your own Mac; each test's ignore note says what it needs. CI does not run them.

## Where each lane runs

CI ([ci.yml](../../../.github/workflows/ci.yml)) runs on pull requests and pushes to `main` and `rust`.

| Job | What it runs |
| --- | --- |
| Native macOS | Format check, workspace tests with `HYPERIDLE_TEST_WEBKIT=1`, release build, launcher check, site, the PostgreSQL runtime, the packaged app from ZIP and DMG, and the startup, recovery and host tests |
| Rust PostgreSQL | The storage, server and runner database tests against PostgreSQL 18 |
