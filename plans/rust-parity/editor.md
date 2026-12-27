# Editing documents in place (try-out T-qra4ep)

## State

Our own editor surface on Rune's text pieces works. `crates/editor` holds the document model,
Markdown load/save, editing rules, and compressed slice-diff undo (no Rune dependency).
`crates/editor/examples/editor.rs` is the try-out window (not the finished surface).

```
cargo run -p hyperidle-editor --example editor -- [file.md]    # Cmd+S saves
cargo run -p hyperidle-editor --example editor -- --bench file.md
```

Verified in Rune's headless driver (12 window tests) and in the real window via `--inspect-socket`
(background, private clipboard):

- Drawn: headings, bold, italic, struck, code, links, nested bullet/numbered/check lists, table,
  quote, code block, hard break, rule, comment highlight.
- Click, drag, Shift+arrows, Up/Down, Home/End, Option/Command word and line moves, double/triple
  click, checkbox ticks, Tab/Shift+Tab, copy/cut/paste, undo/redo, typing shortcuts, select-all.
- Real window: opening, drawing, click, typing, Cmd+A/C/X/V/Z/Shift+Z, and IME preedit/commit.
- Mac Edit menu: Rune installs nil-target Undo/Redo/Cut/Copy/Paste/Select All and `RuneView`
  forwards them through `keyDown:` as `Key::Command(...)`; `crates/menu/src/app_menu.rs` keeps
  them intact. Inside `applications/native`, the editor must be a focusable element using
  `.on_key(...)` (not `App::on_key_capture`, which collides with `sidebar::keys` and steals keys
  from Title, Find, Composer, Comment, and Link fields) and only show `.ime_cursor()` / take
  `App::on_ime` when the document surface holds focus.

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

Debug build, optimised dependencies (`examples/editor.rs --bench`):

| Document | Keystroke median | Worst | With screen reader on |
|---|---|---|---|
| 5,012 lines, 3,444 blocks | 1.1 to 6.4 ms | 16 ms | 6.4 to 10.4 ms |
| 200-row table | 1.3 to 7.0 ms | 15 ms | 2.8 to 8.9 ms |

Undo stores only the changed block slice (`UndoDiff`) using `Rc::ptr_eq` prefix/suffix stripping:
1,000 steps in a 5,040-line (3,248-block) document add ~1.3 MB RSS (down from ~27 MB when copying
the whole block spine per step).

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
  passes; 65 of 66 regression cases in `tests/data/docs.json` match (remaining 1: empty list item
  + blank line ends a list in `markdown-it` but continues in `pulldown-cmark`). Across 2,200
  random torture docs: 93.8% exact on first save, 97.5% on second; rare leftovers are `~~~~`
  strikethrough/flanking edge cases, 1-column table vs setext H2, autolink at end of paragraph,
  and 4 cases where the old JS `shiftDelim` splits surrogate pairs (`🇺🇸`).
- **Editing:** 143 of 144 cases in `tests/data/steps.json` match (remaining 1: undo past your own
  edits empties the doc in old TipTap, ours stops). Across 1,050 generated multi-step sessions
  (5,136 steps): 835/1,050 exact Markdown; leftovers are bold mark-paste rules (`**x**`),
  ProseMirror `CellSelection` / cross-cell Delete, 500 ms paste+Enter undo grouping, and nested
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
- **Not built yet:** reusable surface widget, Option+Up/Down, Page Up/Down, drag-scroll past the
  window edge, HTML paste, rich copy, exact looks (including top-level table outer border),
  autosave 1.2 s, Done, focus mode, title Enter, placeholder, append line, format bar, link box,
  `/` menu, `@` mention, comment highlights/grips, spelling underlines, accurate screen-reader
  letter bounds.

## Next packages, in order (each sized for one agent)

1. **Reusable editor surface + navigation keys** (~450 lines): move `examples/editor.rs` into a
   reusable focusable Rune component (`.focusable(true).on_key(...)`, focus-gated IME), add
   **Option+Up/Down**, **Page Up/Down**, and **drag past the edge** (continue edge auto-scroll
   while pointer is outside the window).
2. **Exact Paper looks** (~350 lines): match `app.css` typography, spacing, list/quote/code
   styles, and top-level table outer 1 px border; fix checkbox focusability and 24×24 hit target.
3. **Knowledge screen wiring** (~400 lines): mount the surface in Knowledge, wire **autosave 1.2 s**
   after typing stops, **Done** button, **title Enter** (moves focus/caret to start of body),
   **focus mode** (distraction-free width/chrome), and "someone else saved" conflict handling.
4. **Format bar, link box, placeholder, and the line under the text** (~450 lines): floating/top
   **format bar**, **link box** (calls `Editor::set_link`), empty-doc **placeholder**, and **the
   line under the text** (click below content to focus/append a paragraph).
5. **Slash menu and @ mention** (~450 lines): **`/` slash menu** (block picker with keyboard
   navigation) and **`@` mention** picker (people/agents) anchored to the caret.
6. **Comment highlights and grips** (~550 lines): map comment ranges between saved Markdown and
   `Editor::marked()`, draw **comment highlights and grips** (drag handles to adjust range).
7. **HTML paste and rich copy** (~400 lines): parse clipboard HTML (`content.html()`) into blocks
   (**HTML paste**, including headings, lists, checklists, tables, links) and write HTML on copy
   (`copy_rich`).
8. **Spelling underlines** (~250 lines): async per-block macOS `NSSpellChecker`
   (`requestCheckingOfString:`) without blocking `view()` or dropping wakes across blocks, wavy
   red underline (matching old app: no right-click suggestions needed for parity).
9. **Screen reader letter positions + VoiceOver/IME hand test** (~350 lines): supply real drawn
   `TextRun` bounds/positions to Rune's accessibility tree (replacing the flat hidden `text_input`),
   then hand-test VoiceOver, Japanese/dead-key IME, and Edit menu shortcuts in `applications/native`.
