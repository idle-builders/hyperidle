# Editing documents in place (T-qra4ep, T-5pf74p)

## State

The surface is mounted on the document page (`applications/native/src/writing.rs` and
`knowledge.rs`), replacing `body_field.rs`. `applications/native/src/field.rs` owns the editing
surface, `crates/editor` holds the model, Markdown load/save, editing rules and undo, and
`design/doc.rs` draws the same blocks for reading and writing.

Use: `Field::default()`, `set_text(&str)`, `markdown() -> String` (written at each call, only on
save/leave — never per keypress or frame), `focus(&mut Tx)`, `view(&field, find, changed)`.
`changed` hears text changes, not caret moves. `main.rs` wires `on_ime` and the blink/drag tick.

```
cargo test -p hyperidle-native -- field::
cargo test -p hyperidle-native -- writing_tests::tools
node tools/parity/record-editor.mjs <old checkout>   # re-records the "bar:" cases of steps.json
node tools/parity/record-paste.mjs <old checkout>    # re-records paste.json (paste, copy, cut)
cargo test -p hyperidle-editor --test paste           # PASTE_CASES=<file> runs another recording
cargo test -p hyperidle-native -- a_key_press_in --ignored --nocapture
cargo test -p hyperidle-native -- real_page_speed_in_long_document_and_large_table --ignored --nocapture
```

The format bar, the link box and the line under the text are in `writing.rs`; which button shows
pressed is `crates/editor/src/active.rs` (TipTap's `isActive`). The old editor configures no
placeholder, so an empty document or line shows no words of its own (seen in the running old app).

Keys are the Mac's in the old window: Home/End/Page scroll the page (with Shift they select, with
Shift or Option pages take the caret), Option+Up/Down by paragraph, the Control keys, and TipTap's
shortcuts. Control+K stays the app's Find, as before.

## Paste, copy and cut (T-qgkrpe)

A port of what the old editor did, over a node tree of its own (`crates/editor/src/tree.rs`):
ProseMirror's replace and fitting (`transform.rs`), an HTML reader (`dom.rs`), ProseMirror's HTML
parser and writer (`html.rs`), linkifyjs' address finder (`links.rs`) and the paste handlers, paste
rules and clipboard shape (`paste.rs`). Native wiring is in `field.rs` (⌘C, ⌘X, ⌘V, and Paste and
Match Style as ⇧⌘V or ⌥⇧⌘V) and `design/doc.rs` (`copies`, for a text that is only read). Copy puts
plain text and HTML. VS Code's language is read from Chromium's clipboard data. HTML is read as the
other app wrote it: only words and shape are taken, nothing is fetched.

Against the real old editor in Chromium:

- `tests/data/paste.json`: 960 of 960 cases.
- Random links (7,000 plain-text pastes): all the same.
- Random copy and cut (about 740): all the same.
- Random broken-up HTML (nesting of junk no program writes): 94 to 97 % the same. Two thirds of
  the rest differ only in where the caret lands after pasting a table with merged cells (which
  saves as `[table]` in both).
- 5 MB pastes: in release, about 23 ms for plain text and 389 ms for repeated short HTML paragraphs (817–899 ms and 2,048 ms in Chromium). These timings exclude native painting.

Not the same: a table with merged cells is not padded to the width of its spans; a few rare mixes
of marks, spaces and addresses are written differently.

## Screen readers and input methods

- **Screen readers:** Rune's tree exposes one `MultilineTextInput` ("Document") that updates live
  while typing and handles `SetTextSelection` and `ReplaceSelectedText`. Its hidden `text_input`
  lays out flat 15pt lines stacked vertically with no scroll offset, headings, indents, or table
  columns (e.g. table cell `B` is drawn at `x > 300`, while the hidden field reports `x = 0`
  local / `40` window). Accurate letter rects need Rune to accept per-run bounds from the drawn
  text elements (which also avoids rebuilding one flat string on every key). Checkboxes also need
  focusability and ≥ 24×24 pt hit targets. Not tested with VoiceOver by hand.
- **Input methods:** Marked text is underlined, stays out of the document until committed, works
  in formatted text and tables, and places the candidate window at the caret.

## Speed and memory

Debug build, a key press with its frame (no graphics card):

| Document | Bare field (median / worst) | Real page (open / median / worst) |
|---|---|---|
| 5,004 lines, 3,893 blocks | 2.8 to 3.1 ms / 6.6 ms | 266 ms / 4.4 ms / 23.4 ms |
| 200-row table | 5.8 to 5.9 ms / 6.9 ms | 21 ms / 6.5 ms / 10.2 ms |

Only the pieces near the window are built (`virtual_rows`); building all of them took 28 ms. A
table is one piece. Undo stores only the changed block slice.

## Pick: our own surface

| Way | Verdict |
|---|---|
| One Rune rich `text_input` | Lost. No tables, no checklists, no lists inside quotes. |
| One Rune `text_input` per block | Lost. Splits selection, drag, and undo across blocks. |
| **Own surface** | Picked. One model, one selection, one undo. |

Rune gives: styled `text`, highlights/underlines, point↔offset hit-testing, IME, key routing,
clipboard, drag auto-scroll, virtual lists, and accessibility hooks. We own: model, Markdown,
editing rules, undo, caret moves, click selection, and table layout.

## Parity with the old editor (TipTap + tiptap-markdown)

Tested against the real old editor in Chromium:

- **Load + save:** 111 of 111 repo `.md` files (`docs/` and `plans/`) match byte-for-byte on both
  passes; 70 of 71 regression cases in `tests/data/docs.json` match (remaining 1: empty list item
  + blank line ends a list in `markdown-it` but continues in `pulldown-cmark`). Across 2,200
  random torture docs: 93.8% exact on first save, 97.5% on second; rare leftovers are `~~~~`
  strikethrough/flanking edge cases, 1-column table vs setext H2, autolink at end of paragraph,
  and 4 cases where the old JS `shiftDelim` splits surrogate pairs (`🇺🇸`).
- **Editing:** 761 of 763 cases in `tests/data/steps.json` match (remaining 2: undo past your own
  edits empties the doc in old TipTap, ours stops; Quote over two table cells, which the old editor
  holds as a selection of cells). The cases named `bar: …` were recorded by pressing the bar, the
  link box and the line in the running old app, with which button then showed pressed. Across 1,050 generated multi-step sessions
  (5,136 steps): 835/1,050 exact Markdown; leftovers are ProseMirror `CellSelection` / cross-cell Delete, 500 ms paste+Enter undo grouping, and nested
  blocks in table cells. Select-all + Delete/Backspace/Cut/Type now leaves a plain empty paragraph,
  matching old TipTap; Select-all + Enter is a no-op.
- **No panics:** 3×60 s fuzzing (1.20M random byte docs, 1.24M random positions, 750k random edit
  sessions / 22.5M steps) passed with zero panics.

Copied old quirks kept on purpose: images dropped on save, bare `|` in table cells, Enter in a
table cell saves `[table]`, HTML saved as `&lt;…&gt;`, soft breaks after marks dropped, mixed
`- [ ]` lists get an empty task item, `__init__` becomes bold.

## Gaps and spelling findings

- **Spelling:** Old `DocEditor.tsx` leaves Chromium `spellcheck` ON (misspelled words are
  underlined), and the old Electron desktop app has no `context-menu` handler (no right-click
  suggestions). The builder's attempt failed for two reasons: (1) calling
  `rune::spell::misspelled(&content, None)` synchronously in `view()` blocks the UI thread on
  `AppleSpell.service` XPC for every block and uses `checkSpellingOfString:startingAt:`, which
  skips sentence language detection (missing `"speling"` in `sample.md` because it is a Dutch
  word); (2) Rune's async macOS path (`crates/rune-spell/src/macos.rs`) uses a single global
  `LATEST_REQUEST`, so checking multiple blocks in one frame drops redraw wakes for earlier
  blocks. Fixing spelling needs per-block async `requestCheckingOfString:` with a wake per reply.
- **Not built yet:** `/`
  menu, spelling underlines, screen-reader letter places.
- **Differs in reading and writing:** the old text counts the space at a line's end as room taken
  (ProseMirror's `white-space: break-spaces`), so a line that is only just full breaks one word
  earlier there. Rune's text layout has no such setting.
- **Differs while writing (8.12 where it can be the same):** a press on a rule does not select it (old TipTap gives `NodeSelection`,
  and Backspace deletes it); no cursor beside a rule or table (old TipTap gives `GapCursor` before
  a rule or table); Control+T does nothing (old Chrome on Mac transposes the two characters around
  the caret) and Control+Y does nothing (old Chrome on Mac yanks from the kill-ring, though
  Control+K is intercepted by Find in HyperIdle; Control+O also does nothing in old Chrome/TipTap);
  holding an arrow at the window's edge moves slower (a move that scrolls takes about 7 frames);
  a selection stops at each line's last glyph rather than extending a few px past the end of wrapped
  lines (Rune's `TextHighlight` has only symmetric horizontal padding). (Note: the `⠿` hover handle
  does not drag in the old app either — it is a CSS `::before` pseudo-element — and `Cmd+Y` redoes
  in both old TipTap and native.)

## Next packages, in order (each sized for one agent)

1. **Slash menu and @ mention** (8.8, ~450 lines): **`/` slash menu** (block picker with keyboard
   navigation) and **`@` mention** picker (people/agents) anchored to the caret.
2. **Spelling underlines** (8.10, ~250 lines): async per-block macOS `NSSpellChecker`
   (`requestCheckingOfString:`) without blocking `view()` or dropping wakes across blocks, wavy
   red underline (matching old app: no right-click suggestions needed for parity).
3. **Screen reader letter positions + VoiceOver/IME hand test** (8.11, ~350 lines): supply real
   drawn `TextRun` bounds/positions to Rune's accessibility tree (replacing the flat hidden
   `text_input`), then hand-test VoiceOver, Japanese/dead-key IME, and Edit menu shortcuts in
   `applications/native`.
