# HyperIdle native thread reader

Opt-in macOS pilot. It reads one conversation from the existing local server.
The reader never writes messages or executes generated HTML. Apps, reviews,
questions, responses and calls are labeled placeholders. Plain text is selectable.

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

The native client only posts to `http://127.0.0.1:$HYPERIDLE_PORT/api/actions/open_thread`.
It bypasses proxies and does not follow redirects. A background worker requests
the full thread two seconds after each response. The reader clears the page on
a failed refresh and retries. A change in permissions takes effect on refresh.
This is polling, with a five-second request timeout and an 8 MiB response cap.
All messages are mounted, so use a small thread. No local history is saved.

## Check the reader

```sh
cargo fmt --check
cargo test --locked
```

For a live check, use a disposable workspace with no runner. With the port
and key exported, this optional setup **writes** a new test thread and 30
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
const { thread } = await action("adjust_thread", { title: "Native reader demo" });
for (let n = 1; n <= 30; n++) {
  await action("send_message", {
    threadId: thread.id,
    text: `Field note ${n} · Zürich → 東京 🌿\nThe blue notebook is beside the window.`,
  });
}
console.log(thread.id);
JS
)"
```

Open the thread in a second client. Append a message and verify the reader
follows it at the bottom. Scroll up, select text with Shift+Arrow, then append
again. The selected words and reading position should hold. Use Jump to latest
to return. Delete the test thread from the second client and check the reader
replaces the entire conversation with an unavailable message on refresh.
