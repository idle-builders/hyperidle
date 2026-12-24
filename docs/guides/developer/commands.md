# Commands

Run from the checkout root.

| Goal | Command |
| --- | --- |
| Check formatting | `cargo fmt --all --check` |
| Check all targets | `cargo check --locked --workspace --all-targets` |
| Run the default tests | `cargo test --locked --workspace` |
| Build optimized binaries | `cargo build --locked --workspace --release` |
| Generate the site after building | `target/release/hyperidle-website "$PWD/target/site"` |

The website generator replaces its output directory. Set `HYPERIDLE_SITE_BASE=/studio/` to serve under a path prefix.

For the desktop bundle follow [Build HyperIdle](getting-started.md).
