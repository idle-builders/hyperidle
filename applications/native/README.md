# Run the native launcher on macOS

Use a disposable profile. This development build reads and sends messages in local conversations. It leaves your existing desktop app and its data alone. Keep the profile private. It contains a local API key.

From the repository root with Node 24 and Rust 1.100.1 installed, run

```sh
npm ci
profile=$(mktemp -d /tmp/hyperidle-XXXXXX)
echo "$profile"
node --import tsx applications/desktop/src/native-local.ts "$profile"
```

Wait for “Native workspace ready”. In a second terminal at the repository root, substitute the printed absolute path.

```sh
cargo run --locked --release --manifest-path applications/native/Cargo.toml -- --profile /tmp/hyperidle-XXXXXX
```

Enter Ada, press Tab, enter Studio and press Return. Expect one “runner started” line in the host terminal. Quit the window with Command-Q and run the same Cargo command. Setup should stay closed and the runner should stay alive.

Open **Getting started**. Return inserts a line break and Command-Return sends. Drafts stay in the local profile, scoped to your workspace, account and conversation. After a lost reply, reopen the conversation to check delivery. **Retry** uses the original message key. Discarding a local draft cannot recall a delivered message.

Press Ctrl-C in the host terminal. The window should show “Reconnecting…” and the runner should drain before the workspace shuts down. Restart the host with the same profile. The window should reconnect automatically even if the port changes.

If the runner exits unexpectedly, check the host log. Once the cause is fixed, send SIGUSR2 to the printed host PID to start a replacement. If the profile key is lost, use a new scratch directory. Keep the original directory intact.

Run the native checks from this directory.

```sh
cargo fmt --check
cargo test --locked
cargo build --release --locked
```
