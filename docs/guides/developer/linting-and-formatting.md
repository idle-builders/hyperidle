# Formatting and code checks

Run `cargo fmt --all --check` and `cargo check --workspace --locked --all-targets` from the repository root. Use `cargo fmt --all` to apply formatting.

Run `cargo test --workspace --locked` after edits. For shell changes, run ShellCheck on the affected scripts and exercise them with a new output directory.
