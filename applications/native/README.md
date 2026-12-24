# Run the native launcher on macOS

Use a disposable profile. This development build reads and sends messages in local conversations. It leaves your existing desktop app and its data alone. Keep the profile private. It contains a local API key.

For the Rust host, server, runner and Rune window, [build the Mac development app](../../tools/app-mac/README.md). It runs without Node. Its relocation test uses a temporary profile. Opening the app from Finder creates a separate, persistent development profile.

## Run the comparison stack with Node

Use the Node launcher for the staged demo and comparisons with the previous server and runner.

Install Node 24, Rust 1.100.1 and the Apple Command Line Tools. From the repository root run

```sh
npm ci
npm run dev:native
```

Keep the printed profile path. Enter Ada, press Tab, enter Studio and press Return. Expect one “runner started” line. Open **Getting started**. Return inserts a line break and Command-Return sends. After a lost reply, reopen the conversation to check delivery. **Retry** uses the original message key. Discarding a local draft cannot recall a delivered message.

Command-Q closes the window and leaves the host and runner working. For Rust development, rebuild and reopen just the window with Cargo. Use the printed profile path in a second terminal at the repository root.

```sh
cargo run --locked --manifest-path applications/native/Cargo.toml -- --profile /tmp/hi-XXXXXX
```

If the host might have stopped, use the launcher to start it if needed and open the window.

```sh
npm run dev:native -- --profile /tmp/hi-XXXXXX
```

Ctrl-C in the terminal that started the host drains the runner and stops the workspace. The same reopen command restarts a stopped profile. To reset, start without a path. The old profile stays on disk until you remove it or macOS clears temporary files.

## Try the demo without model calls

Run `npm run dev:native -- --demo` for a fresh Harbor Studio workspace. It runs the real local service with the runner disabled, including after restart. Keep the terminal open. In another terminal replace the example path with the one it printed.

```sh
npm run dev:native -- --advance /tmp/hi-XXXXXX
```

To check conversation creation, open **New conversation** from Recent. Choose Sam and Mira, give the conversation a title and create it. Type straight into the message field. Send with Command-Return. Reopen the profile and check that the same conversation contains one copy of your message.

To mention an agent, type `@a` in **Trial reminder**. Move between Mira and Rowan with the arrow keys. Escape closes the list without changing the draft. Use Return or Tab to insert a choice, then Command-Return to send. The demo stores the mention without running an agent.

For the trial reminder, run the advance command after each of these actions in **You**.

1. Answer **Reminder timing** with **Day 7**. Leave **Tone** open.
2. Reject **Trial reminder** with “Name the billing day explicitly.”
3. Compare **Revised trial reminder** with the original. Approve once the text names day 10.

The final advance finishes the task. Reopen with `--profile` and search for Day 7 with Command-F. Expect one answer and an open Tone question. To start over, use `--demo` again.

If the runner exits unexpectedly, check the host log. Once the cause is fixed, send SIGUSR2 to the printed host PID to start a replacement. If the profile key is lost, use a new scratch directory. Keep the original directory intact.

Run the native checks from this directory.

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo build --workspace --release --locked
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

## Check the other screens

Use the same demo profile for these checks. The host keeps changes when you quit and reopen the window.

- **Work**. Open the trial task and choose **Open requests in conversation**. Open a question, then use **Back to task**. Questions belong to the conversation, while reviews belong to a task. Open **My order** to move tasks. Clear search before reordering.
- **People**. Open a person's profile to see work they started or an agent's profile for assigned work. Start a conversation and check the recipient list before creating it.
- **Knowledge**. Create a Markdown document, save, reopen and check its revision. Editing from two windows on the same profile is blocked. To test a conflict, change the document through the local API after opening the editor. The stale save should preserve your draft.
- **Workflows**. Create a manual workflow for a person and save it. Check the saved actor and prompt before running it. In demo mode an agent cannot pick up the task.
- **Inbox**. Open a task or document notification and press Escape to return. Mark a conversation seen and check that other unread notifications remain.
- **Find**. Search for a distinctive word in your document or task and open the result. Back should recover the search. Open an HTML app from the conversation to check its isolated preview.
- **Plugins**. Choose a team and install a bundled plugin in the demo. Refresh to check the installed state.

See the [migration ledger](../../plans/phase-2.5/native-coverage.md) for the checks already run and the remaining platform work. Keep installed profiles in the shipping client. The native development build supports shared sign-in through `hyperidle join`, calls and interactive reviews. Physical device and upgrade tests remain open.
