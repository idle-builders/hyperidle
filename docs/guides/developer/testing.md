# Testing

Run `cargo test --locked --workspace` for the default suite. On macOS set `HYPERIDLE_TEST_WEBKIT=1` to include isolated previews and synthetic audio. These tests use generated sounds.

## Database tests

Use an isolated PostgreSQL 18 instance with permission to create disposable databases. Set `HYPERIDLE_TEST_PG` to a local connection string. Never use a production cluster.

```sh
export RUST_TEST_THREADS=2
cargo test --locked -p hyperidle-server -- --include-ignored
cargo test --locked -p hyperidle-storage --lib --test postgres -- --include-ignored
```

For packaged startup, recovery and backup tests, point at the built runtime.

```sh
export HI_POSTGRES_BIN="$PWD/target/PostgreSQL runtime/bin"
cargo test --locked -p hyperidle-storage --test cluster --test restart --test restore -- --ignored
tools/app-mac/test.sh "$PWD/target/HyperIdle Development.app"
```
