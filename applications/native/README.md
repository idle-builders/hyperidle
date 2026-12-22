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

## Try a full handoff

Use a scratch profile and a signed-in local CLI. This starts a real model run. Keep customer data out of this exercise.

1. In **Getting started**, open **Tasks**. Choose your team and program. Ask for a fictional trial reminder. In the completion criteria require the words “Billing starts on day 10.” In the instructions ask the agent to offer Day 7 and Day 9 in a questionnaire, submit a text review without the billing date for this test, revise after rejection, then mark the task done after approval. Explicitly prohibit sending mail or contacting anyone.
2. Close the window while the agent works. Reopen with the same profile. In **You**, answer **Day 7**. Open the review and reject it with “Name the billing day explicitly.”
3. Open the current version. Compare the previous wording and the change note. Approve only if the new text names day 10. Check **Tasks** for both a finished task and an ended session. A saved approval alone proves neither.
4. Restart the host with the same profile. Use **Find** (Command-F) to search for Day 7. Check that the answer itself is highlighted and **Back to search** restores the query.

For a repeatable comparison use two independent questions on the same thread, reminder timing and tone. Leave tone unanswered. Drop the response after saving the timing answer and restart the window. Use **Check pending reply** before considering retry. Expect exactly one timing answer and an open tone question.

## What the comparison showed

On macOS 15.7.1 arm64, both the web and native clients recovered one saved answer after a dropped response. The web result opened the conversation. The native result highlighted the answering message after a host restart. In a separate native reading check the initial window returned 40 of 1,000 messages (about 12 KB). The reader stayed in place as 40 more arrived.

The automated web flow took 695 ms to answer and 696 ms to inspect a revision. Native automation took about 1.3 seconds for three actions to answer during a burst of 100 updates from ten synthetic senders. Opening the revised text took about 430 ms. Each native automation action includes an observation delay. These timings cannot rank human speed. The web idle conversation received 401 WebSocket payload bytes in one minute. An earlier native requests list received 28,470 HTTP body bytes in one minute before a redundant health read was removed. The views differ. Repeat on identical views before drawing conclusions about idle cost.
