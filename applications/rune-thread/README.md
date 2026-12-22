# HyperIdle native conversations

This opt-in macOS pilot opens one local conversation. **Send writes real messages**
using your account and may wake agents. Use a disposable workspace with no runner.
Markdown appears as source text. Apps, reviews, questions, responses and calls
have placeholders. Generated HTML never executes.

## Run

Use Rust stable (tested on Apple Silicon with Rust 1.100.1 and Xcode tools).
Start a local HyperIdle server and complete onboarding. Use the port, person
API key and conversation ID for that same instance. The ID is the part after
`/conversations/` in the thread URL. Only use a local server you control.

From this directory in zsh, replace the example port and ID.

```sh
export HYPERIDLE_PORT=3001
export HYPERIDLE_THREAD_ID='your-thread-id'
read -rs 'HYPERIDLE_API_KEY?Person API key: '
export HYPERIDLE_API_KEY
cargo run --locked --release
unset HYPERIDLE_API_KEY
```

## Reading and writing

- Start with the latest 80 messages. Show earlier adds up to 80 older messages.
  Jump to latest returns to the recent window. Incoming messages extend the list
  so the first visible message stays put while you read.
- Return adds a line. Click Send or press ⌘ Return to send up to 16,384 UTF-16 units.
- If a reply is lost, the client checks your identity and looks for a matching
  sender, request key and text in the refreshed thread. If it still cannot confirm
  delivery, Retry reuses the same text and request key. The server
  recognizes a repeat from the same person in this thread. Discard draft only
  clears the local copy. It cannot recall a message the server already accepted.
- Drafts and retry keys live only in memory. Closing the app or losing access
  clears them. After reopening, check history before sending the same text again.

The worker posts only to the local server at `127.0.0.1`, using `open_thread`
and `send_message`. Only uncertain sends need a `GET /api/health/auth` check.
It bypasses proxies and refuses redirects. It fetches the
full history after sending and after two idle seconds. Send interrupts the idle
wait but waits for any current request. Requests have a five-second timeout and
an 8 MiB response limit. Failed refreshes hide the conversation until a successful
read. A temporary connection loss preserves the draft. Permission changes take
effect when the server reports them.

## Check the pilot

```sh
cargo fmt --check
cargo test --locked
```

For a live check, use a disposable workspace with no runner. With the port
and key exported, this optional setup **writes** a new test thread and 100
messages using the existing server. Run it in the same terminal before
`cargo run` to set the thread ID. It requires Node 24.

```sh
export HYPERIDLE_THREAD_ID="$(node --input-type=module <<'JS'
const { HYPERIDLE_PORT, HYPERIDLE_API_KEY } = process.env;
async function action(name, input) {
  const response = await fetch(`http://127.0.0.1:${HYPERIDLE_PORT}/api/actions/${name}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-API-Key": HYPERIDLE_API_KEY },
    body: JSON.stringify(input),
  });
  const result = await response.json();
  if (!response.ok || !result.ok) throw new Error(`${name}: HTTP ${response.status}`);
  return result.data;
}
const { thread } = await action("adjust_thread", { title: "Native conversation demo" });
for (let n = 1; n <= 100; n++) {
  await action("send_message", {
    threadId: thread.id,
    text: `Field note ${n} · Zürich → 東京 🌿\nThe blue notebook is beside the window.`,
  });
}
console.log(thread.id);
JS
)"
```

Open the thread in a second client. Append a message and verify the app
follows it at the bottom. Scroll up, select text with Shift+Arrow, then append
again. The selected words and reading position should hold. Use Jump to latest
to return.

Copy words from a message into the draft. Add another line and have the second
client post while typing. Verify the draft survives and sends exactly once.
Try Show earlier, then Jump to latest. Finally, delete the thread in the second client and check that the app hides
the history and clears the draft on refresh.

## What to decide before rebuilding

1. **History and freshness.** In the Mac pilot, opening a real 1,000-message
   conversation returned about 408 KB of JSON on every read. The 80-row window
   saves layout work only. Before adding more open threads, test a server-owned
   recent page and a way to ask whether it changed. Edits, deletions, membership
   changes and redactions must invalidate it, even when the last message ID stays
   the same. Check access on every read. Decide on push only after measuring
   the delay people experience and the cost of idle reads.
2. **Draft ownership.** A retry is safe inside this window. Decide whether drafts
   must survive a crash, account switch or workspace change. If yes, scope the
   draft, pending text and retry key to an authenticated person and thread together.
   The request key alone is unique only within a sender and thread.
3. **Interaction fidelity.** Test a real agent question and response next.
   It exercises an action on a particular message, stale state when another
   participant responds first, and resuming the agent. Keep rendering separate
   from the server's authorization and workflow decisions.
4. **Artifacts and writing.** Inventory the HTML artifacts people actually use
   before choosing which need a browser. Separately verify annotated document
   editing, native input methods, accessibility and calls. Plain messages give
   little evidence about these surfaces.
