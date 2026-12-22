# Phase 2C · Can Rune carry the desktop?

**Keep Rune as the leading candidate. Use everyday document editing to decide.** No result justifies building a new UI framework. The strongest remaining reason to switch would be everyday writing or navigation that cannot be made usable without owning a second editor or a lasting framework fork. A separate WebKit window for HTML or calls does not answer that question.

Tested on Apple Silicon, macOS 15.7.1, product d96ac3c11, [pilot 3541bbf1d](https://github.com/idle-builders/hyperidle/commit/3541bbf1df73f25cbb8abee7ec0a56d1b7db0b60), Rune 307a983e. The probes run independently. No production migration or integrated desktop is implied.

## What ran

- **Native input.** Opened the release pilot with 36 captured fixture messages over loopback. The macOS accessibility tree exposed all 36 bodies, authors, history, composer, Send and Jump to latest. With the Swiss keyboard, a dead key then a produced à in the focused field and enabled Send. The automation session failed during the following native paste and undo sequence. Only the headless undo result below is counted.
- **Editing.** [Seven tests](edit.rs) ran in the real Rune runtime without a display. Japanese preedit over the second “trial” survived an incoming message. Commit, undo and redo preserved the intended occurrence. A drag across two messages selected text on both sides of the boundary and retained it through an append. This checks the selected string, not the system clipboard. A 56 KB, 1,000-line repeating draft passed 15 exact middle inserts in a five-line composer.
- **Full-page source editing.** A separate 30-row field at 960 × 800 loaded 600 Markdown sections (39,380 bytes). Replacing sections 300–302 scrolled to the edit and undo restored the entire source and selected range. **Programmatic selection alone did not reveal the range.** After selection the offset stayed at 44,456.25. Reading the focused caret rectangle after layout and scrolling the page by the difference between the caret and viewport centers brought it to the center before editing, with the selected text intact. The test checks alignment within two pixels. This uses the runtime directly. Still check the visible result when clicking a comment in a real window. This does not test rendered rich text, drag handles or slash commands.
- **Review anchors.** A built-in bold mark tracked an insertion. In a separate rich TextEdit test, moving B above A with drag_selection_to kept bold on B alone through move, undo and redo, even though all three lines said “trial”. This exercises the editing model, not a physical drag or a custom comment mark. After moving a block, the original offset still spelled “trial” in the wrong block. A small control matched unique line context and refused identical candidates. Preserve the revision, map edits, and ask for reattachment when ambiguous. Neither a string offset nor an inline style supplies durable comment identity.
- **Artifacts.** A separate nonpersistent WKWebView used the real [frame](../../layers/core-ui/src/app-frame.ts) and [pointer code](../../layers/core-ui/src/page-pointer.ts). An AppKit click doubled the calculator total to $40. A pin followed the button as its width changed from 272 to 142 pixels. The test frame could not read its parent, saw no native handlers or WebRTC, and a data URL fetch failed under connect-src. The [demo pricing page](../../tools/setup/src/demo-world/apps.ts) also switched to Option B (10 days, day 7 email) and the pointer still identified Option B after resize. This is evidence for the tested configuration only. No private workspace inventory, external previews, full navigation policy, persistence or Rune hosting was tested.
- **Calls.** Two local WebRTC peers in a separate trusted WKWebView exchanged 440 and 880 Hz tones. Muting one silenced that sender and its receiver while the other continued. Unmuting restored it. The worklet sent 1,600-sample chunks at 16 kHz to Swift. One run delivered 88,000 samples. Both peers and six contexts closed, both tracks ended and callback counts stayed unchanged from 200 to 700 ms after closure. No microphone, loudspeaker, speech recognition, external signaling or network traversal. Never expose the call bridge to generated content.

## Repeat

From the repository root use Node 24 with dependencies installed, Python 3, Swift, Rust 1.100.1, a Mac desktop and port 59327 free. Fetch the pilot branch if its commit is absent. Run:

```sh
git fetch origin feat/T-xfm4ns-rune-compose
bash plans/phase-2/run.sh
```

The script extracts the pinned pilot into a disposable cache, adds the seven tests, runs the silent call and both artifact fixtures, and prints the results directory. Check sample.png for the selected Option B. The synthetic layout assertions depend on Mac font metrics. The native accessibility check was separate.

## One remaining toolkit decision

Use an English document from the demo. Open the rendered content, change formatting, move a paragraph with a comment past a similar one, jump back to that comment, undo, redo, save and reopen. Compare the stored Markdown and the visible result. A changed passage must keep the right comment or explicitly lose its attachment. Check that an incoming edit leaves the person’s place intact.

Choose Rune if this stays straightforward with its existing editing controls and a small amount of product code. If it requires owning a second rich editor or a long-lived fork, compare the same task in an OS text view before deciding. No generic framework work in this test.

## Verify with the features that need it

- With the real interface, test keyboard and VoiceOver navigation, English dictation, and draft recovery. Fix actual accessibility failures as they arise.
- With calls, test speaker echo, device changes, permission refusal and speech attribution. With artifacts, test focus return, navigation policy and pinned comments. These are host checks, independent of choosing Rune.
- Before Phase 3 implementation, write the agent-facing design separately. Specify repository and build units, process startup and shutdown, wire examples and failure semantics, state ownership, component boundaries, data flows, migration and tests. The earlier proposal is a direction only.
