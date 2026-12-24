# Commands

Run from the checkout root.

```sh
cargo fmt --all --check
cargo check --locked --workspace --all-targets
cargo test --locked --workspace
cargo build --locked --workspace --release
target/release/hyperidle-website "$PWD/target/site"
```

The website generator replaces its output directory. Set `HYPERIDLE_SITE_BASE=/studio/` to serve under a path prefix.

For the desktop bundle follow [Build HyperIdle](getting-started.md).
