# Phase 2C · Can Rune carry the desktop?

**Keep Rune as the leading candidate. Hold the final choice.** No result justifies building a new UI framework. The strongest remaining reason to switch would be everyday writing or navigation that cannot be made usable without owning a second editor or a lasting framework fork. A separate WebKit window for HTML or calls does not answer that question.

Tested on Apple Silicon, macOS 15.7.1, product d96ac3c11, [pilot 3541bbf1d](https://github.com/idle-builders/hyperidle/commit/3541bbf1df73f25cbb8abee7ec0a56d1b7db0b60), Rune 307a983e. The probes run independently. No production migration or integrated desktop is implied.

## What ran

- **Native input.** Opened the release pilot with 36 captured fixture messages over loopback. The macOS accessibility tree exposed all 36 bodies, authors, history, composer, Send and Jump to latest. With the Swiss keyboard, a dead key then a produced à in the focused field and enabled Send. The automation session failed during the following native paste and undo sequence. Only the headless undo result below is counted.
- **Editing.** [Six tests](edit.rs) ran in the real Rune runtime without a display. Japanese preedit over the second “trial” survived an incoming message. Commit, undo and redo preserved the intended occurrence. A drag across two messages selected text on both sides of the boundary and retained it through an append. This checks the selected string, not the system clipboard. A 56 KB, 1,000-line repeating draft passed 15 exact middle inserts in a five-line composer.
- **Full-page source editing.** A separate 30-row field at 960 × 800 loaded 600 Markdown sections (39,380 bytes). Replacing sections 300–302 scrolled to the edit and undo restored the entire source and selected range. **Programmatic selection alone did not reveal the range.** Scroll stayed at 44,456.25 until paste moved it to 22,519. The first assertion requiring automatic reveal failed. The retained test logs both offsets and asserts reveal after editing. A jump to comment needs explicit scrolling and a visible-target check. This does not test rendered rich text, drag handles or slash commands.
- **Review anchors.** A built-in bold mark tracked an insertion. After moving a block, the original offset still spelled “trial” in the wrong block. A small control matched unique line context and refused identical candidates. Preserve the revision, map edits, and ask for reattachment when ambiguous. Neither a string offset nor an inline style supplies durable comment identity.
- **Artifacts.** A separate nonpersistent WKWebView used the real [frame](../../layers/core-ui/src/app-frame.ts) and [pointer code](../../layers/core-ui/src/page-pointer.ts). An AppKit click doubled the calculator total to $40. A pin followed the button as its width changed from 272 to 142 pixels. The test frame could not read its parent, saw no native handlers or WebRTC, and a data URL fetch failed under connect-src. The [demo pricing page](../../tools/setup/src/demo-world/apps.ts) also switched to Option B (10 days, day 7 email) and the pointer still identified Option B after resize. This is evidence for the tested configuration only. No private workspace inventory, external previews, full navigation policy, persistence or Rune hosting was tested.
- **Calls.** Two local WebRTC peers in a separate trusted WKWebView exchanged 440 and 880 Hz tones. Muting one silenced that sender and its receiver while the other continued. Unmuting restored it. The worklet sent 1,600-sample chunks at 16 kHz to Swift. One run delivered 88,000 samples. Both peers and six contexts closed, both tracks ended and callback counts stayed unchanged from 200 to 700 ms after closure. No microphone, loudspeaker, speech recognition, external signaling or network traversal. Never expose the call bridge to generated content.

## Repeat

From the repository root use Node 24 with dependencies installed, Python 3, Swift, Rust 1.100.1, a Mac desktop and port 59327 free. Fetch the pilot branch if its commit is absent. Run:

```sh
git fetch origin feat/T-xfm4ns-rune-compose
bash plans/phase-2/run.sh
```

The script extracts the pinned pilot into a disposable cache, adds the six tests, runs the silent call and both artifact fixtures, and prints the results directory. Check sample.png for the selected Option B. The synthetic layout assertions depend on Mac font metrics. The native accessibility check was separate.

## Remaining decision tests

1. With VoiceOver enabled, navigate the history, hear who wrote a message, select and edit a reply, hear the send state, return to the same position. In an English draft, select a phrase, let an incoming message refresh the conversation, replace the phrase, undo and dictate a correction. Check that the draft, selection and focus survive and nothing sends unexpectedly. The earlier Japanese composition test was an optional stress test. No additional input method is required.
2. Test a rendered document with existing formatting, move a block with a comment, undo and save. Reopen and check the Markdown, pin, caret and accessible reading order. A source buffer alone does not establish this. Compare the cost of owning these behaviors with a native OS text view before committing to custom editor work.
3. For the call surface, use two devices with informed participants. Try permission refusal, headphones and speakers, route changes, overlapping speech and hangup. Remote-only speech must produce no local transcript. Verify no capture after hangup. For artifacts test navigation, popup and permission policy and moving focus back to Rune. These are host requirements regardless of toolkit.
4. Before Phase 3 implementation, write the agent-facing design separately. Specify repository and build units, process startup and shutdown, wire examples and failure semantics, state ownership, component boundaries, data flows, migration and tests. The earlier proposal is a direction only.
